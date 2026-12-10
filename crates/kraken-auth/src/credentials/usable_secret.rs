use base64::{Engine as _, engine::general_purpose::STANDARD};

/// Whether a request signer can use `secret`: it decodes as standard base64,
/// the form Kraken issues. Checked when a secret is entered, so `kraken setup`
/// and `kraken auth set` never save one that fails on the first signed request.
#[must_use]
pub fn is_usable_secret(secret: &str) -> bool {
    STANDARD.decode(secret).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_that_is_not_base64_is_refused() {
        assert!(!is_usable_secret("not base64 !!"));
    }

    #[test]
    fn a_secret_in_the_format_kraken_issues_is_accepted() {
        // 64 bytes, standard base64: the shape of a Kraken private key.
        let secret = "BCEDEGNKX3v+RWNfmNcZTO/\
                      TG0aCpqSk5WyF0yZVLlZzwKBWw9O0MUJxw+Q1BTH+ymsEoqFaGu7gLJDOn+H4qQ==";
        assert!(is_usable_secret(secret));
    }

    #[test]
    fn a_url_safe_secret_is_refused() {
        assert!(!is_usable_secret("ab-_"));
    }
}
