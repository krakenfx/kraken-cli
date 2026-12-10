//! Not in the SDK: one name for every spelling of a pair that differs only in
//! case and slash.

/// A pair spelling compared case- and slash-insensitively, as Kraken matches
/// them: `TSLAx/USD`, `tslax/usd` and `TSLAXUSD` are one name. It does not
/// alias asset codes; `BTCUSD` and `XBTUSD` stay two names.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PairName(String);

impl From<&str> for PairName {
    fn from(spelling: &str) -> Self {
        Self(spelling.replace('/', "").to_uppercase())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spellings_that_differ_in_case_or_slash_are_one_name() {
        for spelling in ["TSLAx/USD", "tslax/usd", "TSLAXUSD"] {
            assert_eq!(
                PairName::from(spelling),
                PairName::from("TSLAxUSD"),
                "{spelling}"
            );
        }
        assert_ne!(PairName::from("BTCUSD"), PairName::from("XBTUSD"));
    }
}
