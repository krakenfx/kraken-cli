use crate::{
    errors::Result,
    output::{self, OutputFormat, summary::Summarize},
    sink::StreamSink,
    venue::FeedFrame,
};
use kraken_core::{
    ChannelMessage, Correlated, SubscribeAck, endpoint::Endpoint, subscribe::ChannelData,
};
use kraken_recording::{CaptureSink, Error as RecordingError, RecordingIntegrity, Sink};
use serde::Serialize;
use std::{
    io::{self, Write},
    marker::PhantomData,
    num::NonZeroU64,
};

/// The stdout view of a stream: JSONL (`-o json`) or one table line per frame.
pub(crate) struct StdoutSink<F = ChannelMessage, W = io::Stdout> {
    format: OutputFormat,
    out: W,
    /// Reused render buffer: each frame is rendered straight into it and the
    /// batch written in a single `write_all`, so a coalesced batch is one
    /// syscall rather than one per frame. Held across calls so a sustained
    /// stream doesn't reallocate it every batch.
    buf: Vec<u8>,
    frame: PhantomData<fn() -> F>,
}

impl<F> StdoutSink<F> {
    pub(crate) fn new(format: OutputFormat) -> Self {
        Self::writing_to(format, io::stdout())
    }
}

impl<F, W: Write> StdoutSink<F, W> {
    pub(crate) fn writing_to(format: OutputFormat, out: W) -> Self {
        Self {
            format,
            out,
            buf: Vec::new(),
            frame: PhantomData,
        }
    }

    /// One line between frames. A write failure ends the stream, as for a
    /// frame.
    fn emit(&mut self, mut line: String) -> kraken_recording::Result<()> {
        line.push('\n');
        write_flushed(&mut self.out, line.as_bytes())
    }

    /// stdout keeps no metadata, so the summary goes to stderr or a lossy
    /// session reports its holes nowhere. Never rewrite `buf` here:
    /// [`record`](Sink::record) already flushed it.
    fn close_out(mut self, summary: RecordingIntegrity) -> kraken_recording::Result<()> {
        // Dropped or unparseable frames are holes in the capture — warn-level, or the
        // default stderr filter (warnings only) would hide exactly the sessions this
        // line exists for.
        if summary.events_dropped > 0 || summary.frames_unparsed > 0 {
            tracing::warn!(
                window_end = %summary.window_end,
                events_dropped = summary.events_dropped,
                frames_unparsed = summary.frames_unparsed,
                reconnect_count = summary.reconnect_count,
                "stream session ended with dropped frames"
            );
        } else {
            tracing::info!(
                window_end = %summary.window_end,
                reconnect_count = summary.reconnect_count,
                "stream session ended"
            );
        }
        self.out.flush().map_err(RecordingError::Io)
    }
}

/// A frame [`StdoutSink`] renders.
pub(crate) trait StdoutFrame {
    /// A render failure propagates like a write failure: fewer lines than
    /// frames would break the NDJSON contract. The caller never writes a batch
    /// whose render failed.
    fn render(&self, format: OutputFormat, buf: &mut Vec<u8>) -> kraken_recording::Result<()>;
}

impl<F: StdoutFrame, W: Write> Sink for StdoutSink<F, W> {
    type Item = F;

    fn record(&mut self, batch: &[F]) -> kraken_recording::Result<()> {
        // Render the whole batch into one buffer first. `io::Stdout` is line-buffered
        // (it wraps a `LineWriter`), so writing frames one at a time flushes
        // the fd on every newline; one `write_all` of the joined batch
        // collapses that into a single write.
        self.buf.clear();
        for frame in batch {
            frame.render(self.format, &mut self.buf)?;
            self.buf.push(b'\n');
        }
        if self.buf.is_empty() {
            return Ok(());
        }
        write_flushed(&mut self.out, &self.buf)
    }
}

impl<W: Write> CaptureSink for StdoutSink<ChannelMessage, W> {
    /// Unlike the rest of the lifecycle (stderr diagnostics), the reconnect
    /// marker is data for the stream consumer — the one line telling it the
    /// venue re-sends full snapshots next, so accumulated state is stale — and
    /// so goes to stdout, between frames. A write failure ends the stream,
    /// same policy as [`record`](Sink::record).
    fn record_reconnect(&mut self, endpoint: Endpoint) -> kraken_recording::Result<()> {
        let line = reconnect_line(self.format, endpoint);
        self.emit(line)
    }

    fn finalize(self, summary: RecordingIntegrity) -> kraken_recording::Result<()> {
        self.close_out(summary)
    }
}

/// A Spot stream's stdout that also prints each subscribe ack echoing the
/// caller's `--req-id`, between frames, so the reply can be matched to its
/// request.
pub(crate) struct AckEcho<W = io::Stdout> {
    stdout: StdoutSink<ChannelMessage, W>,
    req_id: NonZeroU64,
}

impl<W: Write> AckEcho<W> {
    pub(crate) fn new(stdout: StdoutSink<ChannelMessage, W>, req_id: NonZeroU64) -> Self {
        Self { stdout, req_id }
    }
}

impl<W: Write> Sink for AckEcho<W> {
    type Item = ChannelMessage;

    fn record(&mut self, batch: &[ChannelMessage]) -> kraken_recording::Result<()> {
        self.stdout.record(batch)
    }
}

impl<W: Write> StreamSink for AckEcho<W> {
    type Socket = Endpoint;

    fn record_reconnect(&mut self, endpoint: Endpoint) -> kraken_recording::Result<()> {
        CaptureSink::record_reconnect(&mut self.stdout, endpoint)
    }

    /// Each ack prints at most once: a replay, after a refused subscription or
    /// a dropped session, subscribes with no id, so what it grants prints none.
    fn record_ack(&mut self, ack: &Correlated<SubscribeAck>) -> kraken_recording::Result<()> {
        if ack.correlation.req_id != Some(self.req_id.get()) {
            return Ok(());
        }
        let line = correlated_line(self.stdout.format, ack).map_err(unrenderable)?;
        self.stdout.emit(line)
    }

    fn finalize(self, summary: RecordingIntegrity) -> kraken_recording::Result<()> {
        self.stdout.close_out(summary)
    }
}

impl<W: Write> StreamSink for StdoutSink<FeedFrame, W> {
    type Socket = ();

    /// A futures feed prints no reconnect marker: its output is frames only.
    fn record_reconnect(&mut self, (): ()) -> kraken_recording::Result<()> {
        Ok(())
    }

    fn finalize(self, summary: RecordingIntegrity) -> kraken_recording::Result<()> {
        self.close_out(summary)
    }
}

/// A failed write (broken pipe, full disk) ends the stream as `io` rather than
/// streaming into a sink nobody reads.
fn write_flushed(out: &mut impl Write, bytes: &[u8]) -> kraken_recording::Result<()> {
    out.write_all(bytes)
        .and_then(|()| out.flush())
        .map_err(RecordingError::Io)
}

fn unrenderable(error: serde_json::Error) -> RecordingError {
    RecordingError::Damaged(format!("unrenderable frame: {error}"))
}

impl StdoutFrame for ChannelMessage {
    fn render(&self, format: OutputFormat, buf: &mut Vec<u8>) -> kraken_recording::Result<()> {
        match format {
            // Balances frames rename their `type` keys (see `publish_balances`);
            // every other channel serializes straight from the typed frame.
            OutputFormat::Json if matches!(self.body, ChannelData::Balances(_)) => {
                let mut frame = serde_json::to_value(self).map_err(unrenderable)?;
                publish_balances(&mut frame);
                serde_json::to_writer(&mut *buf, &frame).map_err(unrenderable)
            }
            OutputFormat::Json => serde_json::to_writer(&mut *buf, self).map_err(unrenderable),
            OutputFormat::Table => {
                let channel = self.channel().to_string();
                let line = output::table::stream_line(&[
                    ("channel", &channel),
                    ("data", &self.body.summary()),
                ]);
                buf.extend_from_slice(line.as_bytes());
                Ok(())
            }
        }
    }
}

/// A futures frame has no typed fields to summarise, so the table line carries
/// it whole, after the feed it names.
impl StdoutFrame for FeedFrame {
    fn render(&self, format: OutputFormat, buf: &mut Vec<u8>) -> kraken_recording::Result<()> {
        match format {
            OutputFormat::Json => serde_json::to_writer(&mut *buf, self).map_err(unrenderable),
            OutputFormat::Table => {
                let data = serde_json::to_string(self).map_err(unrenderable)?;
                let line = match self.feed() {
                    Some(feed) => output::table::stream_line(&[("feed", feed), ("data", &data)]),
                    None => output::table::stream_line(&[("data", &data)]),
                };
                buf.extend_from_slice(line.as_bytes());
                Ok(())
            }
        }
    }
}

/// One reply with its correlation: JSON is Kraken's reply envelope, table adds
/// the echoed `req_id`.
fn correlated_line<R: Serialize + Summarize>(
    format: OutputFormat,
    reply: &Correlated<R>,
) -> serde_json::Result<String> {
    Ok(match format {
        OutputFormat::Json => serde_json::to_string(reply)?,
        OutputFormat::Table => {
            let req_id = reply.correlation.req_id.map(|id| id.to_string());
            output::table::stream_line(&[
                ("method", &reply.method.to_string()),
                ("req_id", req_id.as_deref().unwrap_or_default()),
                ("result", &reply.result.summary()),
            ])
        }
    })
}

/// The single-line reconnect marker, in the session-lifecycle envelope style
/// (`type` discriminator, flat fields) so consumers key on it like
/// `session_started`. `snapshot_follows` carries the actionable bit: the next
/// frames on this endpoint are full snapshots, not deltas on the old state.
fn reconnect_line(format: OutputFormat, endpoint: Endpoint) -> String {
    let endpoint = endpoint.to_string();
    match format {
        // Insertion order matches the alphabetical order the pinned contract
        // line documents, so the bytes are identical whether serde_json is
        // built with `preserve_order` or without it.
        OutputFormat::Json => serde_json::json!({
            "endpoint": endpoint,
            "snapshot_follows": true,
            "type": "reconnected",
        })
        .to_string(),
        OutputFormat::Table => output::table::stream_line(&[
            ("event", "reconnected"),
            ("endpoint", &endpoint),
            ("data", "fresh snapshot follows"),
        ]),
    }
}

/// Render one one-shot method result (orders, ping) to stdout. JSON
/// serializes the typed result; table shows the method and its one-line
/// summary.
pub(crate) fn print_result<R: Serialize + Summarize>(
    format: OutputFormat,
    method: &str,
    result: &R,
) -> Result<()> {
    let line = match format {
        OutputFormat::Json => serde_json::to_string(result)?,
        OutputFormat::Table => {
            output::table::stream_line(&[("method", method), ("result", &result.summary())])
        }
    };
    write_line(&line)
}

pub(crate) fn print_correlated<R: Serialize + Summarize>(
    format: OutputFormat,
    reply: &Correlated<R>,
) -> Result<()> {
    write_line(&correlated_line(format, reply)?)
}

/// A broken pipe is a clean end (the consumer left), not a failure; any other
/// write failure propagates — an order result that never reached stdout must
/// not exit 0.
fn write_line(line: &str) -> Result<()> {
    let mut out = io::stdout().lock();
    let written = out
        .write_all(line.as_bytes())
        .and_then(|()| out.write_all(b"\n"))
        .and_then(|()| out.flush());
    match written {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(e) => Err(crate::errors::KrakenError::Io(e)),
    }
}

/// The `balances` channel is the one WS channel whose published keys differ
/// from the wire: an entry's ledger `type` serializes as `ledger_type`, a
/// wallet's flavour as `wallet_type`. Applied to the serialized frame at the
/// stdout boundary only — recorded tapes and the in-process typed model keep
/// the wire shape (`balances` is not recordable anyway).
fn publish_balances(frame: &mut serde_json::Value) {
    let Some(entries) = frame
        .get_mut("data")
        .and_then(serde_json::Value::as_array_mut)
    else {
        return;
    };
    for entry in entries {
        rename_key(entry, "type", "ledger_type");
        if let Some(wallets) = entry
            .get_mut("wallets")
            .and_then(serde_json::Value::as_array_mut)
        {
            for wallet in wallets {
                rename_key(wallet, "type", "wallet_type");
            }
        }
    }
}

fn rename_key(value: &mut serde_json::Value, wire: &str, published: &str) {
    if let Some(obj) = value.as_object_mut()
        && let Some(v) = obj.shift_remove(wire)
    {
        obj.insert(published.to_string(), v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn balances_rename_entry_and_wallet_type_keys() {
        let mut frame = json!({
            "channel": "balances", "type": "snapshot",
            "data": [
                { "asset": "BTC", "balance": 1.5,
                  "wallets": [{ "type": "earn", "id": "flexible", "balance": 1.5 }] },
                { "asset": "USD", "balance": 100.0, "type": "trade", "category": "trade" }
            ],
            "sequence": 9
        });
        publish_balances(&mut frame);
        assert_eq!(frame["data"][0]["wallets"][0]["wallet_type"], "earn");
        assert!(frame["data"][0]["wallets"][0].get("type").is_none());
        assert_eq!(frame["data"][1]["ledger_type"], "trade");
        assert!(frame["data"][1].get("type").is_none());
        assert_eq!(
            frame["type"], "snapshot",
            "the frame-envelope type (snapshot/update) is untouched"
        );
    }

    /// Regression: `ws ticker --req-id 7` printed no line carrying the id,
    /// so the subscribe reply could not be matched to its request.
    #[test]
    fn only_the_ack_echoing_the_callers_req_id_is_printed() {
        let ack = |req_id| {
            crate::commands::test_support::granted_ack(req_id)
                .into_acknowledged()
                .expect("a granted subscription")
        };
        let echoed = |req_id| {
            let stdout = StdoutSink::writing_to(OutputFormat::Json, Vec::new());
            let mut sink = AckEcho::new(stdout, NonZeroU64::new(7).unwrap());
            sink.record_ack(&ack(req_id)).unwrap();
            String::from_utf8(sink.stdout.out).unwrap()
        };
        assert_eq!(
            echoed(Some(7)),
            r#"{"method":"subscribe","result":{"symbol":"BTC/USD"},"req_id":7,"time_in":"2026-12-03T06:40:01.386413Z","time_out":"2026-12-03T06:40:01.386425Z"}"#
                .to_owned()
                + "\n"
        );
        assert_eq!(echoed(None), "", "a replay subscribes with no id");
    }

    #[test]
    fn the_json_reconnect_marker_is_the_pinned_contract_line() {
        // A public stream contract: consumers key on this exact shape, so any
        // drift is a breaking change and must fail here first.
        assert_eq!(
            reconnect_line(OutputFormat::Json, Endpoint::Public),
            r#"{"endpoint":"public","snapshot_follows":true,"type":"reconnected"}"#
        );
    }

    fn rendered(format: OutputFormat, frame: &str) -> String {
        let frame: FeedFrame = frame.parse().unwrap();
        let mut buf = Vec::new();
        frame.render(format, &mut buf).unwrap();
        String::from_utf8(buf).unwrap()
    }

    #[test]
    fn a_futures_frame_renders_as_one_table_line_after_its_feed() {
        assert_eq!(
            rendered(
                OutputFormat::Table,
                r#"{"feed":"ticker","product_id":"PF_XBTUSD","bid":1.5}"#
            ),
            r#"feed: ticker  |  data: {"feed":"ticker","product_id":"PF_XBTUSD","bid":1.5}"#
        );
    }

    #[test]
    fn a_futures_frame_without_a_feed_renders_its_data_alone() {
        assert_eq!(
            rendered(OutputFormat::Table, r#"{"event":"alert","message":"m"}"#),
            r#"data: {"event":"alert","message":"m"}"#
        );
    }

    #[test]
    fn the_table_reconnect_marker_is_one_stream_line() {
        assert_eq!(
            reconnect_line(OutputFormat::Table, Endpoint::Auth),
            "event: reconnected  |  endpoint: auth  |  data: fresh snapshot follows"
        );
    }
}
