/// The trading engine that a key is for. Spot and Futures keys are separate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    Spot,
    Futures,
}

/// The env vars that hold an engine's key pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnvNames {
    pub key: &'static str,
    pub secret: &'static str,
}

impl Engine {
    pub fn label(self) -> &'static str {
        match self {
            Self::Spot => "Spot",
            Self::Futures => "Futures",
        }
    }

    /// The one spelling of these names: clap reads the vars under them, and
    /// every message that names a var cites them.
    pub const fn env_names(self) -> EnvNames {
        match self {
            Self::Spot => EnvNames {
                key: "KRAKEN_API_KEY",
                secret: "KRAKEN_API_SECRET",
            },
            Self::Futures => EnvNames {
                key: "KRAKEN_FUTURES_API_KEY",
                secret: "KRAKEN_FUTURES_API_SECRET",
            },
        }
    }
}
