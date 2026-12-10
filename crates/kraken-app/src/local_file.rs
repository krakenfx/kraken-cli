//! Local files a command argument names, read under the front-end's policy.

use crate::errors::{KrakenError, Result};
use kraken_contract::json_input::JsonInput;
use std::path::Path;
use tokio::io::AsyncReadExt as _;

/// Far above any batch Kraken accepts; bounds what a stray path pulls into
/// memory.
const MAX_INPUT_FILE_BYTES: usize = 1024 * 1024;

const BYTE_ORDER_MARK: char = '\u{feff}';

/// Whether a command may read a local file its caller names.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LocalFiles {
    /// The CLI and the shell: the caller's own shell can read the file anyway,
    /// `/dev/stdin` and process substitution included.
    #[default]
    Readable,
    /// A tool server started with `--allow-local-files`. A FIFO would hang the
    /// call, and `/dev/stdin` is the server's own protocol channel.
    RegularFiles,
    /// Any other tool server: a tool call must not read the server's files.
    Refused,
}

impl LocalFiles {
    /// `@path` names a file holding the JSON; anything else is the JSON.
    pub(crate) async fn json_argument(self, argument: String) -> Result<JsonInput> {
        match argument.strip_prefix('@') {
            Some(path) => self.json_file(Path::new(path)).await,
            None => Ok(JsonInput::inline(argument)),
        }
    }

    pub(crate) async fn json_file(self, path: &Path) -> Result<JsonInput> {
        self.read(path).await.map(|text| self.json_input(text))
    }

    /// Only a tool caller names a file it cannot read itself.
    fn json_input(self, text: String) -> JsonInput {
        match self {
            Self::RegularFiles => JsonInput::guarded_file(text),
            Self::Readable | Self::Refused => JsonInput::file(text),
        }
    }

    /// The file's text, without the byte order mark some editors write first.
    async fn read(self, path: &Path) -> Result<String> {
        let unreadable = |e: std::io::Error| {
            KrakenError::Io(std::io::Error::new(
                e.kind(),
                format!("Failed to read input file '{}': {e}", path.display()),
            ))
        };
        match self {
            Self::Readable => {}
            Self::RegularFiles => {
                if !tokio::fs::metadata(path)
                    .await
                    .map_err(unreadable)?
                    .is_file()
                {
                    return Err(KrakenError::Validation(format!(
                        "'{}' is not a regular file; this MCP server reads only those.",
                        path.display()
                    )));
                }
            }
            Self::Refused => {
                return Err(KrakenError::Validation(
                    "This MCP server does not read local files: pass the JSON inline where the \
                     tool takes it, or restart kraken-mcp with --allow-local-files."
                        .into(),
                ));
            }
        }
        let mut bytes = Vec::new();
        // One byte past the cap tells a file at the limit from one over it,
        // and bounds a pipe or device that never ends.
        tokio::fs::File::open(path)
            .await
            .map_err(unreadable)?
            .take(MAX_INPUT_FILE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(unreadable)?;
        if bytes.len() > MAX_INPUT_FILE_BYTES {
            return Err(KrakenError::Validation(format!(
                "Input file '{}' is over the {MAX_INPUT_FILE_BYTES}-byte limit.",
                path.display()
            )));
        }
        let mut text = String::from_utf8(bytes)
            .map_err(|e| unreadable(std::io::Error::new(std::io::ErrorKind::InvalidData, e)))?;
        if text.starts_with(BYTE_ORDER_MARK) {
            text.drain(..BYTE_ORDER_MARK.len_utf8());
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file_holding(bytes: &[u8]) -> tempfile::NamedTempFile {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), bytes).unwrap();
        file
    }

    #[tokio::test]
    async fn a_leading_byte_order_mark_is_not_part_of_the_text() {
        let file = file_holding(b"\xef\xbb\xbf[1]");
        assert_eq!(LocalFiles::Readable.read(file.path()).await.unwrap(), "[1]");
    }

    #[tokio::test]
    async fn a_file_at_the_cap_is_read_and_one_byte_over_is_refused() {
        let at_cap = file_holding(&vec![b' '; MAX_INPUT_FILE_BYTES]);
        assert_eq!(
            LocalFiles::Readable
                .read(at_cap.path())
                .await
                .unwrap()
                .len(),
            MAX_INPUT_FILE_BYTES
        );
        let over = file_holding(&vec![b' '; MAX_INPUT_FILE_BYTES + 1]);
        let error = LocalFiles::Readable.read(over.path()).await.unwrap_err();
        assert_eq!(error.to_json_envelope()["error"], "validation");
        assert!(error.to_string().contains("byte limit"), "{error}");
    }

    #[tokio::test]
    async fn a_tool_server_refuses_a_named_file_without_reading_it() {
        let file = file_holding(b"[1]");
        for refused in [
            LocalFiles::Refused.read(file.path()).await,
            LocalFiles::Refused
                .json_argument(format!("@{}", file.path().display()))
                .await
                .map(|input| input.text().to_owned()),
        ] {
            let error = refused.unwrap_err();
            assert_eq!(error.to_json_envelope()["error"], "validation");
            assert!(error.to_string().contains("--allow-local-files"), "{error}");
        }
    }

    #[test]
    fn only_a_tool_server_guards_the_values_of_a_file_it_read() {
        assert!(
            LocalFiles::RegularFiles
                .json_input("[]".into())
                .withholds_values()
        );
        assert!(
            !LocalFiles::Readable
                .json_input("[]".into())
                .withholds_values()
        );
    }

    #[tokio::test]
    async fn a_tool_server_still_takes_inline_json() {
        let input = LocalFiles::Refused
            .json_argument("[1]".into())
            .await
            .unwrap();
        assert_eq!(input, JsonInput::inline("[1]"));
    }

    /// A FIFO with no writer would block the open, and the call, for good.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_tool_server_allowed_files_refuses_a_fifo_without_opening_it() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("fifo");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(made.success());
        let error = LocalFiles::RegularFiles.read(&fifo).await.unwrap_err();
        assert_eq!(error.to_json_envelope()["error"], "validation");
        assert!(error.to_string().contains("not a regular file"), "{error}");
    }

    #[tokio::test]
    async fn a_tool_server_allowed_files_reads_a_regular_file() {
        let file = file_holding(b"[1]");
        assert_eq!(
            LocalFiles::RegularFiles.read(file.path()).await.unwrap(),
            "[1]"
        );
    }
}
