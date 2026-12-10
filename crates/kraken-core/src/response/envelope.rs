//! The method-reply envelope every reply shares, mirroring the channel side's
//! `DataMessage` envelope.

use super::result::{Method, MethodReply, SubscribeAck};
use crate::{
    RequestEffect, SpotRejection,
    error::{Error, Result},
    wire::Request,
};
use serde::{Deserialize, Serialize, Serializer};
use serde_with::skip_serializing_none;

/// A method reply envelope — order replies, `pong`, and subscribe/unsubscribe
/// acks all share this shape. The method-tagged result body is flattened in, so
/// serde decodes it straight into its typed [`MethodReply`] at ingest;
/// [`Self::into_result`] extracts the one a request statically expects.
#[derive(Debug, Clone, Deserialize)]
pub struct MethodResponse {
    #[serde(flatten)]
    pub reply: MethodReply,
    /// Some replies (e.g. `pong`) omit `success`; absent reads as success.
    pub success: Option<bool>,
    pub error: Option<String>,
    /// On a *rejected* subscribe, the server names the offending pair at the
    /// top level (captured live: `{"error":"Currency pair not supported
    /// BOGUS/NOPE","method": "subscribe","success":false,"symbol":"BOGUS/
    /// NOPE",...}`) — a successful ack nests its echo under `result`
    /// instead. The connection actor evicts by this.
    pub symbol: Option<String>,
    #[serde(flatten)]
    pub correlation: Correlation,
}

/// What ties a reply to its request, under Kraken's names.
#[skip_serializing_none]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Correlation {
    /// The request's `req_id`, echoed.
    pub req_id: Option<u64>,
    /// When the server received the request (RFC 3339). Feeds the live
    /// monitor's latency and clock-offset estimate, never the trade path.
    pub time_in: Option<String>,
    /// When the server sent the reply (RFC 3339).
    pub time_out: Option<String>,
}

/// A request's typed result and the reply that carried it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Correlated<T> {
    /// The method Kraken named its reply with: `pong` answers a `ping`.
    pub method: Method,
    pub result: T,
    pub correlation: Correlation,
}

/// Published as Kraken frames the reply
/// (<https://docs.kraken.com/api/docs/websocket-v2/add_order>): `method`,
/// `result` when the method carries one, then the correlation.
impl<T: Serialize> Serialize for Correlated<T> {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        #[skip_serializing_none]
        #[derive(Serialize)]
        struct Envelope<'a, T> {
            method: Method,
            result: Option<&'a T>,
            #[serde(flatten)]
            correlation: &'a Correlation,
        }
        Envelope {
            method: self.method,
            result: self.method.carries_result().then_some(&self.result),
            correlation: &self.correlation,
        }
        .serialize(s)
    }
}

impl MethodResponse {
    pub fn method(&self) -> Method {
        self.reply.method()
    }

    /// A reply is a failure only if it explicitly carries `success: false`.
    pub fn is_success(&self) -> bool {
        self.success != Some(false)
    }

    /// The subscription a subscribe or unsubscribe reply echoes.
    pub fn acknowledgement(&self) -> Option<&SubscribeAck> {
        match &self.reply {
            MethodReply::Subscribe(ack) | MethodReply::Unsubscribe(ack) => ack.as_ref(),
            _ => None,
        }
    }

    /// A successful subscribe or unsubscribe ack: the granted subscription
    /// beside the correlation that names the request it answers.
    pub fn into_acknowledged(self) -> Option<Correlated<SubscribeAck>> {
        if !self.is_success() {
            return None;
        }
        let method = self.method();
        let (MethodReply::Subscribe(Some(ack)) | MethodReply::Unsubscribe(Some(ack))) = self.reply
        else {
            return None;
        };
        Some(Correlated {
            method,
            result: ack,
            correlation: self.correlation,
        })
    }

    /// Extract the typed result a request statically expects, assuming the
    /// method's default effect. See [`Self::into_correlated`].
    pub fn into_result<P: Request>(self) -> Result<P::Response> {
        self.into_correlated::<P>(RequestEffect::from_writes(P::WRITES_ORDERS))
            .map(|reply| reply.result)
    }

    /// The typed result beside its correlation, decoded with the effect of the
    /// request actually sent. A correlated server rejection becomes
    /// [`Error::ServerRejected`]; an id-less one — the server refused the whole
    /// frame before correlating — becomes [`Error::FrameRejected`], so batch
    /// callers can tell the two apart. Anything but the expected result
    /// variant is a parse error.
    pub fn into_correlated<P: Request>(
        self,
        effect: RequestEffect,
    ) -> Result<Correlated<P::Response>> {
        if self.success == Some(false) {
            let rejection = self
                .error
                .and_then(|message| SpotRejection::from_codes(vec![message], effect))
                .unwrap_or_else(|| SpotRejection::Reported("unknown error".to_owned()));
            return Err(match self.correlation.req_id {
                None => Error::FrameRejected(rejection),
                Some(_) => Error::ServerRejected(rejection),
            });
        }
        let method = self.method();
        let result = P::extract(self.reply).ok_or_else(|| {
            Error::protocol(format!("reply did not carry a {} result", P::METHOD))
        })?;
        Ok(Correlated {
            method,
            result,
            correlation: self.correlation,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AddOrderParams, BatchAddParams, Inbound, PingParams};

    #[test]
    fn a_captured_subscribe_rejection_names_its_symbol_at_the_top_level() {
        let frame = r#"{"error":"Currency pair not supported BOGUS/NOPE","method":"subscribe","req_id":7,"success":false,"symbol":"BOGUS/NOPE","time_in":"2026-07-07T17:23:59.172238Z","time_out":"2026-07-07T17:23:59.172284Z"}"#;
        let Inbound::Method(resp) = frame.parse::<Inbound>().unwrap() else {
            panic!("a subscribe ack classifies as a method reply");
        };
        assert!(!resp.is_success());
        assert_eq!(resp.symbol.as_deref(), Some("BOGUS/NOPE"));
        assert!(matches!(resp.reply, MethodReply::Subscribe(None)));
        assert_eq!(resp.correlation.req_id, Some(7));
    }

    #[test]
    fn a_captured_subscribe_success_nests_its_echo_under_result() {
        let frame = r#"{"method":"subscribe","req_id":7,"result":{"channel":"ticker","event_trigger":"trades","snapshot":true,"symbol":"BTC/USD"},"success":true,"time_in":"2026-07-07T17:23:59.172238Z","time_out":"2026-07-07T17:23:59.172284Z"}"#;
        let Inbound::Method(resp) = frame.parse::<Inbound>().unwrap() else {
            panic!("a subscribe ack classifies as a method reply");
        };
        assert!(resp.is_success());
        assert!(resp.symbol.is_none());
        assert!(matches!(resp.reply, MethodReply::Subscribe(Some(_))));
    }

    #[test]
    fn classifies_method_reply_and_projects_result() {
        let reply =
            r#"{"method":"add_order","success":true,"result":{"order_id":"OXXX"},"req_id":9}"#;
        match reply.parse::<Inbound>().unwrap() {
            Inbound::Method(resp) => {
                assert_eq!(resp.correlation.req_id, Some(9));
                assert!(resp.is_success());
                let r = resp.into_result::<AddOrderParams>().unwrap();
                assert_eq!(r.order_id.as_deref(), Some("OXXX"));
            }
            _ => panic!("expected a method reply"),
        }
    }

    /// Regression: `ws ping --req-id 5` printed `{"method":"pong"}`, so no
    /// reply could be matched to its request. Each published reply keeps
    /// Kraken's envelope; the `pong` frame is a live capture.
    #[test]
    fn a_correlated_reply_publishes_as_kraken_frames_it() {
        fn published<P: Request>(frame: &str) -> serde_json::Value {
            let Inbound::Method(resp) = frame.parse::<Inbound>().unwrap() else {
                panic!("a method reply");
            };
            let effect = RequestEffect::from_writes(P::WRITES_ORDERS);
            serde_json::to_value(resp.into_correlated::<P>(effect).unwrap()).unwrap()
        }
        let pong = r#"{"method":"pong","req_id":5,"time_in":"2026-12-03T06:40:01.386413Z","time_out":"2026-12-03T06:40:01.386425Z"}"#;
        assert_eq!(
            published::<PingParams>(pong),
            serde_json::from_str::<serde_json::Value>(pong).unwrap()
        );
        let order = published::<AddOrderParams>(
            r#"{"method":"add_order","success":true,"result":{"order_id":"OXXX"},"req_id":9}"#,
        );
        assert_eq!(
            (
                &order["method"],
                &order["result"]["order_id"],
                &order["req_id"]
            ),
            (&"add_order".into(), &"OXXX".into(), &9.into())
        );
        let batch = published::<BatchAddParams>(
            r#"{"method":"batch_add","success":true,"result":[{"order_id":"A"},{"order_id":"B"}],"req_id":3}"#,
        );
        assert_eq!(
            (&batch["result"][1]["order_id"], &batch["req_id"]),
            (&"B".into(), &3.into())
        );
    }

    #[test]
    fn server_rejection_becomes_a_server_error() {
        let reply = r#"{"method":"add_order","success":false,"error":"EOrder:Bad","req_id":9}"#;
        let Inbound::Method(resp) = reply.parse::<Inbound>().unwrap() else {
            panic!("expected a method reply");
        };
        let err = resp.into_result::<AddOrderParams>().unwrap_err();
        assert!(matches!(err, Error::ServerRejected(m) if m.message() == "EOrder:Bad"));
    }

    #[test]
    fn an_id_less_rejection_brands_as_a_frame_rejection() {
        // No `req_id` echo: the server refused the frame before correlating, so the
        // rejection answers the whole request, not one id — batch callers key on this.
        let reply = r#"{"method":"add_order","success":false,"error":"EOrder:Bad"}"#;
        let Inbound::Method(resp) = reply.parse::<Inbound>().unwrap() else {
            panic!("expected a method reply");
        };
        let err = resp.into_result::<AddOrderParams>().unwrap_err();
        assert!(matches!(err, Error::FrameRejected(m) if m.message() == "EOrder:Bad"));
    }

    #[test]
    fn a_typed_order_reply_requires_verification_unless_only_validating() {
        for req_id in [Some(1), None] {
            let reply: MethodResponse = serde_json::from_value(serde_json::json!({
                "method": "add_order", "req_id": req_id, "success": false,
                "error": "EAPI:Rate limit exceeded, EGeneral:Internal error:5"
            }))
            .unwrap();
            let write = reply.clone().into_result::<AddOrderParams>().unwrap_err();
            assert!(write.is_verify_first(), "{write:?}");
            assert_eq!(matches!(write, Error::FrameRejected(_)), req_id.is_none());

            let read = reply
                .into_correlated::<AddOrderParams>(RequestEffect::ReadOnly)
                .unwrap_err();
            assert!(!read.is_verify_first(), "{read:?}");
        }
    }

    #[test]
    fn subscribe_ack_parses_wire_timestamps() {
        let ack = r#"{"method":"subscribe","success":true,"result":{"channel":"ticker"},
            "time_in":"2026-06-27T17:26:08.596889Z","time_out":"2026-06-27T17:26:08.596933Z"}"#;
        let Inbound::Method(resp) = ack.parse::<Inbound>().unwrap() else {
            panic!("expected a method reply");
        };
        assert_eq!(
            resp.correlation.time_in.as_deref(),
            Some("2026-06-27T17:26:08.596889Z")
        );
        assert_eq!(
            resp.correlation.time_out.as_deref(),
            Some("2026-06-27T17:26:08.596933Z")
        );
    }

    #[test]
    fn an_absent_result_decodes_to_none_not_an_error() {
        let reply = r#"{"method":"cancel_order","success":false,"error":"EOrder:Unknown order"}"#;
        let Inbound::Method(resp) = reply.parse::<Inbound>().unwrap() else {
            panic!("expected a method reply");
        };
        assert!(matches!(resp.reply, MethodReply::CancelOrder(None)));
    }

    #[test]
    fn a_result_body_on_pong_is_a_hard_error() {
        let reply = r#"{"method":"pong","result":{"unexpected":true},"req_id":1}"#;
        assert!(reply.parse::<Inbound>().is_err());
    }

    /// [`Method`] is derived from [`MethodReply`], but its wire strings come
    /// from strum's snake_case while the reply tags come from serde's — two
    /// casing algorithms that could diverge on a future name. Pin their
    /// agreement here. A bare `{method, req_id}` frame is every method's
    /// minimal reply (rejections omit `result`; `ping`/`pong` never carry
    /// one), so all eleven must decode from it.
    #[test]
    fn every_method_in_the_catalogue_dispatches_to_a_reply() {
        use strum::IntoEnumIterator;
        for method in Method::iter() {
            let raw = format!(r#"{{"method":"{method}","req_id":1}}"#);
            let Ok(Inbound::Method(resp)) = raw.parse::<Inbound>() else {
                panic!("method `{method}` has no MethodReply counterpart");
            };
            assert_eq!(
                resp.method(),
                method,
                "reply → method mapping must round-trip for `{method}`"
            );
        }
    }
}
