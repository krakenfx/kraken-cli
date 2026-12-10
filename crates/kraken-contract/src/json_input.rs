//! JSON command input, and how a refusal of it is worded.

use serde::de::DeserializeOwned;
use serde_json::error::Category;
use std::fmt;

/// Command JSON and where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonInput {
    text: String,
    origin: Origin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    Inline,
    File,
    /// A file named by a tool caller, whose values an error must not repeat.
    GuardedFile,
}

impl JsonInput {
    pub fn inline(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            origin: Origin::Inline,
        }
    }

    /// Text read from a file the caller named and can read themselves.
    pub fn file(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            origin: Origin::File,
        }
    }

    /// Text read from a file a tool caller named: the server's, not theirs.
    pub fn guarded_file(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            origin: Origin::GuardedFile,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_file(&self) -> bool {
        self.origin != Origin::Inline
    }

    /// Whether an error about this input must leave out the values it read.
    pub fn withholds_values(&self) -> bool {
        self.origin == Origin::GuardedFile
    }

    pub fn decode<T: DeserializeOwned>(&self) -> Result<T, JsonFault> {
        serde_json::from_str(&self.text).map_err(|error| self.fault(error))
    }

    /// `error`, from decoding this input or a value taken from it.
    pub fn fault(&self, error: serde_json::Error) -> JsonFault {
        JsonFault {
            error,
            origin: self.origin,
        }
    }
}

/// A decode failure. Serde's full message, except for a guarded file: only its
/// position and kind, because serde quotes the keys and values it read and a
/// tool caller can name a file that is not the batch it meant.
#[derive(Debug)]
pub struct JsonFault {
    error: serde_json::Error,
    origin: Origin,
}

impl fmt::Display for JsonFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.origin != Origin::GuardedFile {
            return self.error.fmt(f);
        }
        let kind = match self.error.classify() {
            Category::Syntax => "malformed JSON",
            Category::Eof => "JSON that ends early",
            Category::Data => "a key or value of the wrong shape",
            Category::Io => "an unreadable value",
        };
        f.write_str(kind)?;
        // `from_value` errors carry no position: line 0 means none.
        if self.error.line() != 0 {
            write!(
                f,
                " at line {}, column {}",
                self.error.line(),
                self.error.column()
            )?;
        }
        f.write_str(" (values from a file are not echoed)")
    }
}

impl std::error::Error for JsonFault {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "FAKE-SECRET-TOKEN";

    #[derive(Debug, serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    #[expect(dead_code, reason = "decoded only to be refused")]
    struct Row {
        size: u64,
    }

    #[test]
    fn a_guarded_file_fault_names_its_position_and_kind_but_no_key_or_value() {
        for (json, kind) in [
            (format!(r#"[{{"{SECRET}":1}}]"#), "wrong shape"),
            (format!(r#"[{{"size":"{SECRET}"}}]"#), "wrong shape"),
            (r#"[{"size":1}"#.to_owned(), "ends early"),
            (r#"[{"size":1} x"#.to_owned(), "malformed JSON"),
        ] {
            let fault = JsonInput::guarded_file(json)
                .decode::<Vec<Row>>()
                .unwrap_err()
                .to_string();
            assert!(!fault.contains(SECRET), "{fault}");
            assert!(fault.contains(kind), "{fault}");
            assert!(fault.contains("line 1, column"), "{fault}");
        }
    }

    #[test]
    fn an_inline_or_readable_file_fault_keeps_the_value_the_caller_wrote() {
        let json = format!(r#"[{{"{SECRET}":1}}]"#);
        for input in [JsonInput::inline(&json), JsonInput::file(&json)] {
            let fault = input.decode::<Vec<Row>>().unwrap_err().to_string();
            assert!(fault.contains(SECRET), "{fault}");
        }
    }

    #[test]
    fn a_guarded_file_fault_without_a_position_names_only_its_kind() {
        let input = JsonInput::guarded_file("[]");
        let error = serde_json::from_value::<u64>(serde_json::json!(SECRET)).unwrap_err();
        let fault = input.fault(error).to_string();
        assert!(!fault.contains(SECRET), "{fault}");
        assert!(!fault.contains("line"), "{fault}");
    }
}
