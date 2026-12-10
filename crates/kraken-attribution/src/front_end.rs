use crate::{McpClient, header::Header};

/// The binary a command ran through.
#[derive(Clone, Debug, PartialEq, Eq, strum::Display)]
#[strum(serialize_all = "snake_case")]
pub enum FrontEnd {
    /// `kraken`: one command per process.
    Cli,
    /// `kraken-shell`: one command per line.
    Shell,
    /// `kraken-mcp`: one command per tool call, from the client that named
    /// itself at `initialize`, if it did.
    Mcp(Option<McpClient>),
}

impl Header for FrontEnd {
    const NAME: &'static str = "X-Kraken-Front-End";
}

#[cfg(test)]
mod tests {
    use super::*;

    // Request logs filter on these values.
    #[test]
    fn each_front_end_has_its_own_wire_name() {
        let names = [FrontEnd::Cli, FrontEnd::Shell, FrontEnd::Mcp(None)].map(|f| f.to_string());

        assert_eq!(names, ["cli", "shell", "mcp"]);
    }
}
