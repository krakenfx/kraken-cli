use crate::header::Header;
use std::fmt;
use uuid::Uuid;

/// One run of one command: a CLI run, a shell line or a tool call. Every
/// request the run sends carries it, so request logs count commands, not
/// requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvocationId(Uuid);

impl From<Uuid> for InvocationId {
    fn from(id: Uuid) -> Self {
        Self(id)
    }
}

impl fmt::Display for InvocationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl Header for InvocationId {
    const NAME: &'static str = "X-Kraken-Invocation-Id";
}
