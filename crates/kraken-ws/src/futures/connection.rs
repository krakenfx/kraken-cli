//! One feed's connection actor: dial, subscribe (signing the challenge for a
//! private feed), then read and ping until the socket drops; reconnect paced by
//! the shared [`Backoff`] until shutdown, a fatal failure, or a spent budget.

use super::{
    FeedError, FeedEvent, FeedFrame, FeedName, SocketError, Subscription,
    challenge::CHALLENGE_TIMEOUT,
    frame::{Control, Request, Subscribe},
};
use crate::{
    backoff::{Backoff, ReconnectPolicy},
    connection::publish,
    transport::{ConnEvent, ConnReader, ConnWriter, Transport, close_quietly},
};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub(super) const PING_INTERVAL: Duration = Duration::from_secs(45);

pub(crate) struct FeedConnection<T: Transport> {
    pub(super) transport: T,
    pub(super) subscription: Subscription,
    pub(super) policy: ReconnectPolicy,
    pub(super) events_tx: mpsc::UnboundedSender<FeedEvent>,
    /// Cancelled when the client handle drops; every phase races it.
    pub(super) shutdown: CancellationToken,
}

/// How one session ended.
enum Served {
    Stop,
    Dropped,
    Failed(FeedError),
}

impl<T: Transport> FeedConnection<T> {
    fn feed(&self) -> FeedName {
        self.subscription.feed()
    }

    fn emit(&self, event: FeedEvent) {
        publish(&self.events_tx, &self.shutdown, &self.feed(), event);
    }

    fn fail(&self, error: FeedError) {
        self.emit(FeedEvent::Failed(error));
    }

    /// Drive the feed until shutdown, a fatal failure, or a spent budget.
    pub(crate) async fn run(self) {
        let feed = self.feed();
        let mut backoff = Backoff::new(self.policy);
        tracing::info!(%feed, "connecting");
        loop {
            let Some(dialed) = self
                .shutdown
                .run_until_cancelled(self.transport.connect())
                .await
            else {
                return;
            };
            // A give-up after a failed dial names that failure.
            let dial_error = match dialed {
                Err(error) => {
                    tracing::warn!(%feed, %error, "connection failed, retrying");
                    self.emit(FeedEvent::ConnectFailed);
                    Some(SocketError::from(error))
                }
                Ok((writer, reader)) => {
                    // `tokio::time::Instant`, so stability is testable under paused time.
                    let started = tokio::time::Instant::now();
                    let served = self.serve(writer, reader).await;
                    backoff.note_session(started.elapsed());
                    match served {
                        Served::Stop => return,
                        Served::Failed(error) => return self.fail(error),
                        Served::Dropped => {
                            tracing::warn!(%feed, "disconnected, reconnecting");
                            self.emit(FeedEvent::Disconnected);
                            None
                        }
                    }
                }
            };
            let attempts = backoff.attempts();
            if backoff.is_exhausted() {
                let error = match dial_error {
                    Some(last_error) => FeedError::DialExhausted {
                        attempts,
                        last_error,
                    },
                    None => FeedError::ConnectionLost { attempts },
                };
                tracing::error!(%feed, %error, "giving up the feed");
                return self.fail(error);
            }
            tracing::debug!(
                %feed,
                attempt = attempts + 1,
                max = self.policy.max_attempts,
                "reconnecting"
            );
            if !backoff.wait(&self.shutdown).await {
                return;
            }
        }
    }

    async fn serve(&self, mut writer: T::Writer, mut reader: T::Reader) -> Served {
        // Bound before matching: the raced future borrows the writer, and a match
        // scrutinee's temporary would hold that borrow across the close arms.
        let subscribed = self
            .shutdown
            .run_until_cancelled(self.subscribe(&mut writer, &mut reader))
            .await;
        match subscribed {
            None => {
                close_quietly(&mut writer, self.feed()).await;
                return Served::Stop;
            }
            Some(Err(error)) => {
                close_quietly(&mut writer, self.feed()).await;
                return Served::Failed(error);
            }
            Some(Ok(())) => {}
        }
        self.emit(FeedEvent::Connected);
        self.stream(&mut writer, &mut reader).await
    }

    /// Put the subscribe on the wire; a private feed first trades its
    /// challenge for a signature.
    async fn subscribe(
        &self,
        writer: &mut T::Writer,
        reader: &mut T::Reader,
    ) -> Result<(), FeedError> {
        let feed = self.feed();
        match &self.subscription {
            Subscription::Public { products, .. } => {
                tracing::info!(%feed, "subscribing");
                let subscribe = Subscribe::Public {
                    feed,
                    product_ids: products,
                };
                writer
                    .send_frame(&Request::Subscribe(subscribe))
                    .await
                    .map_err(|error| FeedError::SubscribeSend(error.into()))
            }
            Subscription::Private { signer, .. } => {
                tracing::debug!(%feed, "requesting challenge for auth");
                let api_key = signer.api_key();
                writer
                    .send_frame(&Request::Challenge { api_key })
                    .await
                    .map_err(|error| FeedError::ChallengeSend(error.into()))?;
                let challenge = tokio::time::timeout(CHALLENGE_TIMEOUT, self.challenge(reader))
                    .await
                    .map_err(|_elapsed| FeedError::ChallengeTimeout)??;
                let signed = signer.sign(&challenge).map_err(FeedError::Signing)?;
                tracing::info!(%feed, "subscribing (private, signed challenge)");
                let subscribe = Subscribe::Private {
                    feed,
                    api_key,
                    original_challenge: &challenge,
                    signed_challenge: &signed,
                };
                writer
                    .send_frame(&Request::Subscribe(subscribe))
                    .await
                    .map_err(|error| FeedError::SignedSubscribeSend(error.into()))
            }
        }
    }

    /// Read until the venue answers the challenge request; anything before it
    /// (the connect `info`) is skipped.
    async fn challenge(&self, reader: &mut T::Reader) -> Result<String, FeedError> {
        loop {
            let frame = match reader.recv().await {
                ConnEvent::Frame(text) => self.parse(&text),
                ConnEvent::Closed => return Err(FeedError::ClosedBeforeChallenge),
                ConnEvent::Error(error) => return Err(FeedError::ChallengeStream(error.into())),
            };
            match frame.as_ref().and_then(FeedFrame::control) {
                Some(Control::Challenge(Some(challenge))) => {
                    tracing::debug!(feed = %self.feed(), "challenge received");
                    return Ok(challenge.to_owned());
                }
                Some(Control::Error(message)) => {
                    let message = message.unwrap_or("unknown").to_owned();
                    return Err(FeedError::ChallengeRejected(message));
                }
                Some(Control::Challenge(None) | Control::Ack) | None => {}
            }
        }
    }

    /// Forward data and ping until the socket drops, the venue reports an
    /// error, or shutdown fires.
    async fn stream(&self, writer: &mut T::Writer, reader: &mut T::Reader) -> Served {
        let feed = self.feed();
        let mut ping = tokio::time::interval(PING_INTERVAL);
        ping.tick().await; // consume the immediate first tick
        loop {
            tokio::select! {
                // Shutdown first, so a stop is honoured even on a busy socket.
                biased;

                () = self.shutdown.cancelled() => {
                    tracing::info!(%feed, "shutting down connection");
                    close_quietly(writer, self.feed()).await;
                    return Served::Stop;
                }

                event = reader.recv() => match event {
                    ConnEvent::Frame(text) => {
                        if let Some(error) = self.forward(&text) {
                            close_quietly(writer, self.feed()).await;
                            return Served::Failed(error);
                        }
                    }
                    ConnEvent::Closed => {
                        tracing::debug!(%feed, "closed by server");
                        return Served::Dropped;
                    }
                    ConnEvent::Error(error) => {
                        tracing::debug!(%feed, %error, "stream error");
                        return Served::Dropped;
                    }
                },

                _ = ping.tick() => {
                    if let Err(error) = writer.send_frame(&Request::Ping).await {
                        tracing::warn!(%feed, %error, "keepalive send failed; reconnecting");
                        return Served::Dropped;
                    }
                }
            }
        }
    }

    /// Publish a data frame. The venue's `error` event ends the feed; its
    /// other replies are consumed.
    fn forward(&self, text: &str) -> Option<FeedError> {
        let frame = self.parse(text)?;
        match frame.control() {
            Some(Control::Error(message)) => Some(FeedError::Venue(
                message.unwrap_or("unknown error").to_owned(),
            )),
            Some(Control::Ack | Control::Challenge(_)) => None,
            None => {
                self.emit(FeedEvent::Frame(frame));
                None
            }
        }
    }

    /// A frame that is not JSON is counted, then dropped.
    fn parse(&self, text: &str) -> Option<FeedFrame> {
        match text.parse() {
            Ok(frame) => Some(frame),
            Err(error) => {
                tracing::warn!(feed = %self.feed(), %error, "ignoring unparseable inbound frame");
                self.emit(FeedEvent::ParseFailure);
                None
            }
        }
    }
}
