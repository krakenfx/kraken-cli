//! A REPL line split into arguments the way a POSIX shell quotes them, with no
//! expansion.

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ShellSyntaxError {
    #[error("unclosed single quote")]
    UnclosedSingleQuote,
    #[error("unclosed double quote")]
    UnclosedDoubleQuote,
    #[error("trailing backslash")]
    TrailingBackslash,
}

#[derive(Clone, Copy)]
enum Quote {
    Single,
    Double,
}

/// Split one REPL line into arguments without expanding shell syntax.
pub(crate) fn shell_words(line: &str) -> std::result::Result<Vec<String>, ShellSyntaxError> {
    use Quote::{Double, Single};

    let mut words = Vec::new();
    // An explicit empty argument is distinct from a gap between words.
    let mut current = None;
    let mut quote = None;
    let mut chars = line.chars();

    while let Some(ch) = chars.next() {
        match (quote, ch) {
            (Some(Single), '\'') | (Some(Double), '"') => quote = None,
            (None, '\'' | '"') => {
                current.get_or_insert_with(String::new);
                quote = Some(if ch == '\'' { Single } else { Double });
            }
            // Only these are escapes inside double quotes, as in POSIX sh:
            // https://pubs.opengroup.org/onlinepubs/9699919799/utilities/V3_chap02.html#tag_18_02_03
            (Some(Double), '\\') => match chars.next() {
                Some(escaped @ ('"' | '\\' | '$' | '`')) => {
                    current.get_or_insert_with(String::new).push(escaped);
                }
                Some('\n') => {}
                Some(literal) => current
                    .get_or_insert_with(String::new)
                    .extend(['\\', literal]),
                None => return Err(ShellSyntaxError::UnclosedDoubleQuote),
            },
            (None, '\\') => match chars.next() {
                Some('\n') => {}
                Some(escaped) => current.get_or_insert_with(String::new).push(escaped),
                None => return Err(ShellSyntaxError::TrailingBackslash),
            },
            (None, ' ' | '\t') => words.extend(current.take()),
            _ => current.get_or_insert_with(String::new).push(ch),
        }
    }
    match quote {
        Some(Single) => Err(ShellSyntaxError::UnclosedSingleQuote),
        Some(Double) => Err(ShellSyntaxError::UnclosedDoubleQuote),
        None => {
            words.extend(current);
            Ok(words)
        }
    }
}

/// Words joined so that [`shell_words`] reads them back unchanged.
pub(crate) fn join_words(words: &[String]) -> String {
    words
        .iter()
        .map(|word| {
            if word.is_empty() || word.contains([' ', '\t', '"', '\'', '\\']) {
                format!("\"{}\"", word.replace('\\', "\\\\").replace('"', "\\\""))
            } else {
                word.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_words_quoted() {
        assert_eq!(
            shell_words("ticker \"XBT USD\" --verbose").unwrap(),
            vec!["ticker", "XBT USD", "--verbose"]
        );
    }

    #[test]
    fn shell_words_single_quoted() {
        assert_eq!(
            shell_words("ticker 'XBT USD'").unwrap(),
            vec!["ticker", "XBT USD"]
        );
    }

    #[test]
    fn shell_words_keeps_explicit_empty_arguments() {
        assert_eq!(
            shell_words(r#"  command ""    '' pre"mid"'end' ""''  "#).unwrap(),
            vec!["command", "", "", "premidend", ""]
        );
        assert_eq!(
            shell_words("a \\\n b").unwrap(),
            vec!["a", "b"],
            "an escaped newline is no argument"
        );
    }

    #[test]
    fn shell_words_preserves_literal_and_escaped_whitespace() {
        assert_eq!(
            shell_words("command\t'ä#中\nvalue' \"two\\ words\" 'literal\\' tail\\ ").unwrap(),
            vec![
                "command",
                "ä#中\nvalue",
                "two\\ words",
                "literal\\",
                "tail "
            ]
        );
    }

    #[test]
    fn a_backslash_in_double_quotes_escapes_only_what_posix_sh_escapes() {
        assert_eq!(
            shell_words(r#""C:\Users\x" "a\"b" "a\\b" "a\$b" "a\`b" "a\'b" a\b"#).unwrap(),
            vec!["C:\\Users\\x", "a\"b", "a\\b", "a$b", "a`b", "a\\'b", "ab"]
        );
    }

    #[test]
    fn an_escaped_newline_continues_the_word() {
        assert_eq!(
            shell_words("one\\\ntwo \"three\\\nfour\"").unwrap(),
            vec!["onetwo", "threefour"]
        );
    }

    #[test]
    fn shell_words_rejects_incomplete_input() {
        for (line, error) in [
            ("command 'unclosed", ShellSyntaxError::UnclosedSingleQuote),
            ("command \"unclosed", ShellSyntaxError::UnclosedDoubleQuote),
            (
                "command \"unclosed\\",
                ShellSyntaxError::UnclosedDoubleQuote,
            ),
            ("command incomplete\\", ShellSyntaxError::TrailingBackslash),
        ] {
            assert_eq!(shell_words(line), Err(error));
        }
    }

    proptest::proptest! {
        #[test]
        fn joined_words_read_back_unchanged(words in proptest::collection::vec("(?s).*", 0..6)) {
            proptest::prop_assert_eq!(shell_words(&join_words(&words)).unwrap(), words);
        }
    }
}
