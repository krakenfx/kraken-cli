use serde::{Deserialize, Serialize};
use std::fmt;

/// An opaque id, serialized as its bare string so a journal or state file
/// reads the same whichever build wrote it.
macro_rules! string_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl From<String> for $name {
            fn from(id: String) -> Self {
                Self(id)
            }
        }

        impl From<&str> for $name {
            fn from(id: &str) -> Self {
                Self(id.to_owned())
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

pub(crate) use string_id;

string_id!(
    /// A fill's id, minted from the same sequence as the account's orders.
    FillId
);
string_id!(
    /// A futures history entry's id, minted from the account's sequence.
    EventId
);

/// The `PREFIX00001` ids one account mints from a single counter.
#[derive(Debug, Clone, Copy)]
pub(crate) struct IdSequence(&'static str);

impl IdSequence {
    pub(crate) const fn new(prefix: &'static str) -> Self {
        Self(prefix)
    }

    pub(crate) fn id(self, n: u64) -> String {
        format!("{}{n:05}", self.0)
    }

    /// The counter value `id` was minted at; `None` for an id from elsewhere.
    pub(crate) fn number(self, id: &str) -> Option<u64> {
        id.strip_prefix(self.0)?.parse().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_minted_id_reads_back_its_number_and_a_foreign_one_does_not() {
        let paper = IdSequence::new("PAPER-");
        assert_eq!(paper.id(7), "PAPER-00007");
        assert_eq!(paper.number("PAPER-00007"), Some(7));
        assert_eq!(paper.number("OABCDE-12345-FGHIJK"), None);
    }

    #[test]
    fn an_id_serializes_as_its_bare_string() {
        let id = crate::OrderId::from("FP-00001");
        assert_eq!(serde_json::to_string(&id).unwrap(), r#""FP-00001""#);
    }
}
