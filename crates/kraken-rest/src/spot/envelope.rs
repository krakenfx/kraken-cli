//! Spot's response envelope, `{"error": [..], "result": ..}`, shared by every
//! endpoint.

use super::{Access as _, Endpoint};
use crate::{
    RestError,
    transport::{BodyLog, Delivery, Reply, parse_json},
};
use kraken_core::{RequestEffect, SpotRejection};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::value::RawValue;

#[derive(Deserialize)]
struct Envelope<'a> {
    #[serde(default)]
    error: Vec<String>,
    #[serde(borrow)]
    result: Option<&'a RawValue>,
}

/// Kraken reports rejections with a 200 as often as with a 4xx.
pub(super) fn decode<E: Endpoint>(request: &E, reply: &Reply) -> Result<E::Response, RestError> {
    let effect = match request.delivery() {
        Delivery::AtMostOnce => RequestEffect::MayWrite,
        Delivery::Retryable => RequestEffect::ReadOnly,
    };
    decode_as(E::PATH, E::Access::BODY_LOG, effect, reply)
        .map(|response| request.normalise(response))
}

fn decode_as<T: DeserializeOwned>(
    endpoint: &'static str,
    body_log: BodyLog,
    effect: RequestEffect,
    reply: &Reply,
) -> Result<T, RestError> {
    reply.trace(body_log);
    let envelope = match parse_json::<Envelope<'_>>(endpoint, &reply.body) {
        Ok(envelope) => envelope,
        Err(_) if !reply.status.is_success() => {
            return Err(RestError::status(reply.status, &reply.body));
        }
        Err(e) => return Err(e),
    };
    if let Some(rejection) = SpotRejection::from_codes(envelope.error, effect) {
        return Err(rejection.into());
    }
    if !reply.status.is_success() {
        return Err(RestError::status(reply.status, &reply.body));
    }
    let result = envelope.result.map_or("null", RawValue::get);
    parse_json(endpoint, result.as_bytes())
}

/// A download's body is the file itself; only a failure is an envelope.
pub(super) fn file(reply: Reply) -> Result<Vec<u8>, RestError> {
    reply.trace(BodyLog::SizeOnly);
    if let Ok(envelope) = serde_json::from_slice::<Envelope<'_>>(&reply.body)
        && let Some(rejection) = SpotRejection::from_codes(envelope.error, RequestEffect::ReadOnly)
    {
        return Err(rejection.into());
    }
    if !reply.status.is_success() {
        return Err(RestError::status(reply.status, &reply.body));
    }
    Ok(reply.body)
}

/// Decodes a captured envelope the way a live reply is decoded, before its
/// endpoint normalises it, for fixture tests.
#[cfg(test)]
pub(crate) fn decode_fixture<T: DeserializeOwned>(path: &str) -> Result<T, RestError> {
    let reply = crate::test_venue::fixture_reply("spot", path);
    decode_as(
        "fixture",
        BodyLog::SizeOnly,
        RequestEffect::ReadOnly,
        &reply,
    )
}
