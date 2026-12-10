//! Flag parsing and context resolution: [`AppContext::from_cli`] resolves
//! flags, env and stored keys once; [`AppContext::from_cli_with_fallback`]
//! lets a REPL line override only what it typed.

use crate::{
    commands::workspace_guard::LedgerScope,
    config::{self, StoredKeys, UrlOverride},
    errors::{self, Result},
    local_file::LocalFiles,
    output::OutputFormat,
    telemetry::ClientIdentity,
    url_policy::{self, DeferredOverride, Destination, HostPolicy},
    venue::{
        AttributionConsent, Endpoints, OAuthSettings, SpotStreamUrls, StreamEndpoints, TlsPolicy,
        VenueConfig, Venues,
    },
};
use clap::{ArgMatches, CommandFactory, FromArgMatches, Parser, parser::ValueSource};
use kraken_attribution::{Attribution, FrontEnd, McpClient};
use kraken_auth::{Engine, KeyTiers, Supplied};
use kraken_contract::command::Command;
use secrecy::SecretString;
use std::collections::HashSet;
use strum::IntoEnumIterator;

/// clap's built-in `bool` + `env` parser is strict (`true`/`false` only) and
/// errors at parse time on `1`/`yes`/empty, which would break the documented
/// `KRAKEN_DANGER_*=1` convention. This parser never errors.
fn parse_danger_toggle(value: &str) -> std::result::Result<bool, std::convert::Infallible> {
    Ok(matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes"
    ))
}

/// Whether a long flag (without its `--`) carries a credential, whose value
/// must never be stored.
pub fn is_credential_flag(long: &str) -> bool {
    long == "otp" || long.ends_with("-key") || long.ends_with("-secret")
}

/// Treats blank and `default` scopes as the flat account.
///
/// Other values remain verbatim so whitespace and spelling errors fail at the
/// validation boundary instead of selecting a different account.
fn normalize_workspace(workspace: Option<String>) -> Option<String> {
    workspace
        .filter(|w| !w.trim().is_empty())
        .filter(|w| w != kraken_workspace::DEFAULT_WORKSPACE)
}

/// A global setting a REPL line inherits from its session unless it types it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::EnumIter)]
pub(crate) enum Global {
    Output,
    Yes,
    ApiUrl,
    FuturesUrl,
    WsPublicUrl,
    WsAuthUrl,
    WsL3Url,
    WsFuturesUrl,
    OauthClientId,
    OauthAuthorizeUrl,
    FeedbackEndpoint,
    WsReconnectBaseMs,
    ApiKey,
    ApiSecret,
    SpotEnvKey,
    FuturesEnvKey,
    Otp,
    Workspace,
    Monitor,
    DangerAcceptInvalidCerts,
    DangerAllowAnyUrlHost,
    NoAttribution,
    NoUpdateCheck,
}

impl Global {
    /// The clap ids of the arguments that set it. An env key pair is one
    /// setting: a line that types either half supplies the pair.
    fn arg_ids(self) -> &'static [&'static str] {
        match self {
            Self::Output => &["output"],
            Self::Yes => &["yes"],
            Self::ApiUrl => &["api_url"],
            Self::FuturesUrl => &["futures_url"],
            Self::WsPublicUrl => &["ws_public_url"],
            Self::WsAuthUrl => &["ws_auth_url"],
            Self::WsL3Url => &["ws_l3_url"],
            Self::WsFuturesUrl => &["ws_futures_url"],
            Self::OauthClientId => &["oauth_client_id"],
            Self::OauthAuthorizeUrl => &["oauth_authorize_url"],
            Self::FeedbackEndpoint => &["feedback_endpoint"],
            Self::WsReconnectBaseMs => &["ws_reconnect_base_ms"],
            Self::ApiKey => &["api_key"],
            Self::ApiSecret => &["api_secret"],
            Self::SpotEnvKey => &["spot_api_key", "spot_api_secret"],
            Self::FuturesEnvKey => &["futures_api_key", "futures_api_secret"],
            Self::Otp => &["otp"],
            Self::Workspace => &["workspace"],
            Self::Monitor => &["monitor"],
            Self::DangerAcceptInvalidCerts => &["danger_accept_invalid_certs"],
            Self::DangerAllowAnyUrlHost => &["danger_allow_any_url_host"],
            Self::NoAttribution => &["no_attribution"],
            Self::NoUpdateCheck => &["no_update_check"],
        }
    }
}

/// The globals a REPL line typed, as opposed to inherited from the environment
/// or from its session; [`Cli::parse_line`] reads them.
#[derive(Clone, Debug, Default)]
pub struct LineFlags(HashSet<Global>);

impl LineFlags {
    /// `matches` must come from [`Cli`]'s parser, which knows every id.
    fn from_matches(matches: &ArgMatches) -> Self {
        let typed = |id: &&str| matches.value_source(id) == Some(ValueSource::CommandLine);
        Self(
            Global::iter()
                .filter(|global| global.arg_ids().iter().any(typed))
                .collect(),
        )
    }

    fn contains(&self, global: Global) -> bool {
        self.0.contains(&global)
    }
}

/// What a context resolves its globals against besides its own flags.
#[derive(Clone, Copy)]
enum Scope<'a> {
    /// A one-shot run or the MCP host: clap's flag > env > default, and
    /// clients of its own, built with `identity`.
    Alone { identity: &'a ClientIdentity },
    /// A REPL line over its session: a global it typed overrides the
    /// session's value, and everything else is the session's, env included.
    Line {
        session: &'a AppContext,
        typed: &'a LineFlags,
    },
}

impl<'a> Scope<'a> {
    fn session(self) -> Option<&'a AppContext> {
        match self {
            Self::Alone { .. } => None,
            Self::Line { session, .. } => Some(session),
        }
    }

    /// The session `global` falls back to: none when the line typed it.
    fn inherits(self, global: Global) -> Option<&'a AppContext> {
        match self {
            Self::Line { session, typed } if !typed.contains(global) => Some(session),
            Self::Alone { .. } | Self::Line { .. } => None,
        }
    }

    /// The line's value, or its session's for a global the line did not type.
    fn pick<T>(self, global: Global, line: T, session: impl FnOnce(&AppContext) -> T) -> T {
        match self.inherits(global) {
            Some(context) => session(context),
            None => line,
        }
    }

    /// The line's own value. Its session's arrives otherwise: a key as the
    /// session tier of the ranking.
    fn own<T>(self, global: Global, line: Option<T>) -> Option<T> {
        self.pick(global, line, |_| None)
    }

    /// A toggle a session keeps on: a line can switch it on, never off.
    fn sticky(self, global: Global, line: bool, session: impl Fn(&AppContext) -> bool) -> bool {
        self.session().is_some_and(&session) || self.pick(global, line, &session)
    }

    /// The session's endpoint, or the line's override checked against the
    /// URL policy and labelled with the flag and env var that set it.
    fn url(
        self,
        global: Global,
        setting: UrlOverride,
        line: Option<&str>,
        hosts: HostPolicy,
        session: impl FnOnce(&Endpoints) -> Option<String>,
    ) -> Result<Option<String>> {
        match self.inherits(global) {
            Some(context) => Ok(session(context.venues.endpoints())),
            None => url_policy::resolve_override(line, hosts, Destination::Api)
                .map_err(|e| e.labelled(&setting.label())),
        }
    }

    /// The line's override or its session's, unchecked until its one command
    /// runs, under the line's host policy.
    fn deferred(
        self,
        global: Global,
        line: Option<String>,
        hosts: HostPolicy,
        session: impl FnOnce(&Venues) -> &DeferredOverride,
    ) -> DeferredOverride {
        let raw = self.pick(global, line, |s| {
            session(&s.venues).raw().map(str::to_owned)
        });
        DeferredOverride::new(raw, hosts)
    }
}

/// Runtime context assembled from global CLI flags and config.
#[derive(Clone)]
pub struct AppContext {
    pub format: OutputFormat,
    /// `--workspace` > `$KRAKEN_WORKSPACE`, `None` for the flat layout
    /// (`default` included). The raw name only: admission resolves it into
    /// the ledger.
    pub workspace: Option<String>,
    pub force: bool,
    pub(crate) no_update_check: bool,
    /// The binary running the commands: requests name it, and so do paper
    /// journal entries.
    pub(crate) front_end: FrontEnd,
    pub(crate) local_files: LocalFiles,
    pub(crate) streaming: StreamSettings,
    /// Every client a command reaches, with its endpoints, sign-in settings
    /// and TLS policy.
    pub(crate) venues: Venues,
    pub(crate) supplied_keys: SuppliedKeys,
    /// What admission resolved for the one command this context runs; `None`
    /// until then.
    pub(crate) admitted: Option<LedgerScope>,
}

/// What only the live Spot streams (`ws`, `streamd`, `record`) read, through
/// [`stream::run`](crate::stream::run).
#[derive(Clone, Default)]
pub(crate) struct StreamSettings {
    /// `None` when `--monitor` is unset.
    pub(crate) monitor: Option<crate::monitor::MonitorConfig>,
}

/// The keys this line supplied, as `auth set` stores and reports them. Signing
/// uses the venues' accounts, never these.
#[derive(Clone, Default)]
pub(crate) struct SuppliedKeys {
    /// The flag-tier secret (stdin/file/flag), kept so `auth set` can persist
    /// it.
    pub(crate) api_secret: Option<SecretString>,
    /// `KRAKEN_API_KEY` and `KRAKEN_API_SECRET` are both set, so a stored Spot
    /// key is never used, whatever this command's own flags are.
    pub(crate) spot_env_key: bool,
}

impl AppContext {
    /// Who a journal entry is written by: the MCP server or the CLI.
    pub(crate) fn origin(&self) -> kraken_paper::spot::account::Origin {
        use kraken_paper::spot::account::Origin;
        match self.front_end {
            FrontEnd::Mcp(_) => Origin::Mcp,
            FrontEnd::Cli | FrontEnd::Shell => Origin::Cli,
        }
    }

    pub(crate) fn attributed(&self, attribution: Attribution) -> Self {
        Self {
            venues: self.venues.attributed(attribution),
            ..self.clone()
        }
    }

    /// The stored keys read again, for a long-lived tool server whose
    /// `auth login` or `auth switch` changed them. Flag and env keys stay, as
    /// do the clients.
    #[must_use]
    pub fn with_current_stored_keys(&self, stored: &StoredKeys) -> Self {
        Self {
            venues: self.venues.with_current_stored_keys(stored),
            ..self.clone()
        }
    }

    /// This context as a long-lived tool server's.
    ///
    /// Keeps the credentials and URLs the entry point already resolved, and
    /// overrides only what serving tool calls requires: machine output, no
    /// interactive prompt (acknowledgment is enforced at the tool layer
    /// instead), and none of the secret-bearing flag tiers, which exist to feed
    /// `auth set` and must not be reachable from a tool call. Every call shares
    /// the venues' connection pool.
    #[must_use]
    pub fn for_tool_server(&self, local_files: LocalFiles) -> Self {
        Self {
            format: crate::output::OutputFormat::Json,
            supplied_keys: SuppliedKeys {
                api_secret: None,
                ..self.supplied_keys.clone()
            },
            force: true,
            front_end: FrontEnd::Mcp(None),
            local_files,
            // The server never drives the streaming `stream::run` path.
            streaming: StreamSettings { monitor: None },
            ..self.clone()
        }
    }

    /// This tool server context for one call from `client`.
    #[must_use]
    pub fn for_tool_call(&self, client: Option<McpClient>) -> Self {
        Self {
            front_end: FrontEnd::Mcp(client),
            ..self.clone()
        }
    }

    /// This context as the shell's, which every line's context inherits.
    #[must_use]
    pub fn for_shell(self) -> Self {
        Self {
            front_end: FrontEnd::Shell,
            ..self
        }
    }

    /// This context admitted to `scope`, for the one command it runs.
    #[must_use]
    pub(crate) fn admitted(&self, scope: LedgerScope) -> Self {
        Self {
            admitted: Some(scope),
            ..self.clone()
        }
    }

    /// This context in another workspace, its admission dropped: the command
    /// it composes is admitted to that workspace afresh.
    #[must_use]
    pub(crate) fn rescoped(&self, workspace: Option<String>) -> Self {
        Self {
            workspace,
            admitted: None,
            ..self.clone()
        }
    }

    /// The scope this command was admitted to.
    pub(crate) fn scope(&self) -> Result<&LedgerScope> {
        self.admitted.as_ref().ok_or_else(|| {
            errors::KrakenError::Config("the command ran without being admitted".into())
        })
    }

    /// The ledger this command was admitted to, resolved once.
    pub(crate) fn ledger(&self) -> Result<&kraken_workspace::Ledger> {
        self.scope()?.ledger()
    }

    /// The config root this command was admitted under.
    pub(crate) fn config_root(&self) -> Result<&std::path::Path> {
        self.scope()?.root()
    }

    /// Whether [`Self::confirm_destructive`] asks a person rather than
    /// passing on `--yes` or refusing a pipeline.
    pub(crate) fn prompts_a_person(&self) -> bool {
        !self.force && std::io::IsTerminal::is_terminal(&std::io::stdin())
    }

    /// A yes/no prompt that aborts on decline; `--yes` skips it, and MCP pins
    /// `force` because its tool layer acknowledges instead. The executor asks
    /// declared questions; a leaf asks only one it learns while running.
    pub(crate) fn confirm_destructive(&self, prompt: &str) -> Result<()> {
        if self.force {
            return Ok(());
        }
        // A pipeline can never answer the prompt; refuse with the fix instead
        // of surfacing dialoguer's raw "IO error: not a terminal".
        if !self.prompts_a_person() {
            return Err(errors::KrakenError::Validation(format!(
                "confirmation needed ({prompt}), but stdin is not a terminal — re-run with --yes"
            )));
        }
        let confirmed = dialoguer::Confirm::new()
            .with_prompt(prompt)
            .default(false)
            .interact()
            .map_err(|e| errors::KrakenError::Config(format!("Prompt error: {e}")))?;
        if confirmed {
            Ok(())
        } else {
            Err(errors::KrakenError::Validation(
                "Operation cancelled by user".into(),
            ))
        }
    }

    /// Validates the URLs clap resolved (the sign-in page and feedback ingest
    /// wait for their one command) and adds the stdin/file secret sources.
    /// Reads no file: `identity` and `stored` come from the front-end's edge.
    pub fn from_cli(cli: &Cli, identity: ClientIdentity, stored: &StoredKeys) -> Result<Self> {
        Self::from_globals(&cli.globals, identity, stored)
    }

    /// Assemble the runtime context from the global options alone.
    ///
    /// The entry every product shares: `kraken-shell` and `kraken-mcp` have no
    /// command tree to parse, only the same flags pointing at the same account.
    pub fn from_globals(
        globals: &GlobalArgs,
        identity: ClientIdentity,
        stored: &StoredKeys,
    ) -> Result<Self> {
        Self::build(
            globals,
            Scope::Alone {
                identity: &identity,
            },
            stored,
        )
    }

    /// A REPL line over its session `base`: a global the line typed overrides
    /// the session's and is validated as a one-shot run validates it; an env
    /// var never overrides a flag the session started with.
    pub fn from_cli_with_fallback(
        cli: &Cli,
        base: &AppContext,
        line: LineFlags,
        stored: &StoredKeys,
    ) -> Result<Self> {
        Self::build(
            &cli.globals,
            Scope::Line {
                session: base,
                typed: &line,
            },
            stored,
        )
    }

    fn build(cli: &GlobalArgs, scope: Scope<'_>, stored: &StoredKeys) -> Result<Self> {
        let own_secret = match scope {
            Scope::Alone { .. } => resolve_secret_source(cli)?,
            // Stdin is the line reader, so a line honours the inline flag only.
            Scope::Line { .. } => repl_line_secret(&cli.credentials)?,
        };
        let config = venue_config(cli, scope, own_secret.clone())?;
        let venues = match scope {
            Scope::Alone { identity } => Venues::resolve(config, identity.clone(), stored)?,
            Scope::Line { session, .. } => session.venues.reconfigured(config, stored)?,
        };
        let spot_env = env_key(&cli.connection, Engine::Spot);
        Ok(Self {
            format: scope
                .pick(Global::Output, cli.interactive.output, |s| Some(s.format))
                .unwrap_or(OutputFormat::Table),
            workspace: scope.pick(
                Global::Workspace,
                normalize_workspace(cli.connection.workspace.clone()),
                |s| s.workspace.clone(),
            ),
            force: scope.sticky(Global::Yes, cli.interactive.yes, |s| s.force),
            no_update_check: scope.sticky(
                Global::NoUpdateCheck,
                cli.connection.no_update_check,
                |s| s.no_update_check,
            ),
            // A REPL line runs through the shell that started it.
            front_end: scope
                .session()
                .map_or(FrontEnd::Cli, |s| s.front_end.clone()),
            local_files: scope
                .session()
                .map_or(LocalFiles::Readable, |s| s.local_files),
            streaming: stream_settings(cli, scope),
            venues,
            admitted: None,
            supplied_keys: SuppliedKeys {
                api_secret: scope.pick(Global::ApiSecret, own_secret, |s| {
                    s.supplied_keys.api_secret.clone()
                }),
                spot_env_key: scope.pick(Global::SpotEnvKey, spot_env.is_complete(), |s| {
                    s.supplied_keys.spot_env_key
                }),
            },
        })
    }
}

fn venue_config(
    cli: &GlobalArgs,
    scope: Scope<'_>,
    own_secret: Option<SecretString>,
) -> Result<VenueConfig> {
    let connection = &cli.connection;
    let hosts = if scope.sticky(
        Global::DangerAllowAnyUrlHost,
        connection.danger_allow_any_url_host,
        |s| s.venues.host_policy() == HostPolicy::AnyHost,
    ) {
        HostPolicy::AnyHost
    } else {
        HostPolicy::KrakenOnly
    };
    let tls = if scope.sticky(
        Global::DangerAcceptInvalidCerts,
        connection.danger_accept_invalid_certs,
        |s| s.venues.tls().accepts_invalid_certs(),
    ) {
        TlsPolicy::DangerAcceptInvalidCerts
    } else {
        TlsPolicy::Verified
    };
    // Warned here, where the flag is resolved: this target passes the default
    // stderr filter (`kraken_app=warn`), so the safety notice survives log
    // configurations that would filter the transport crates' own warnings out.
    if tls.accepts_invalid_certs() {
        tracing::warn!(
            "TLS certificate verification is DISABLED. Connections are vulnerable to \
             man-in-the-middle attacks. Do NOT use this in production."
        );
    }
    let flag = Supplied {
        key: scope.own(Global::ApiKey, cli.credentials.api_key.clone()),
        secret: scope.own(Global::ApiSecret, own_secret),
    };
    let key_tiers = |engine: Engine, flag: Supplied| KeyTiers {
        flag,
        env: scope
            .own(env_global(engine), Some(env_key(connection, engine)))
            .unwrap_or_default(),
        session: scope.session().and_then(|s| match engine {
            Engine::Spot => s.venues.spot().key().cloned(),
            Engine::Futures => s.venues.futures().key().cloned(),
        }),
    };
    Ok(VenueConfig {
        tls,
        hosts,
        endpoints: endpoints(connection, scope, hosts)?,
        oauth: oauth_settings(connection, scope, hosts),
        feedback: scope.deferred(
            Global::FeedbackEndpoint,
            connection
                .feedback_endpoint
                .as_deref()
                .map(str::trim)
                .filter(|url| !url.is_empty())
                .map(str::to_owned),
            hosts,
            Venues::feedback_endpoint,
        ),
        spot_key: key_tiers(Engine::Spot, flag.clone()),
        futures_key: key_tiers(Engine::Futures, flag),
        otp: scope.pick(Global::Otp, connection.otp.clone(), |s| {
            s.venues.otp().cloned()
        }),
        consent: if scope.sticky(Global::NoAttribution, connection.no_attribution, |s| {
            s.venues.attribution().is_opted_out()
        }) {
            AttributionConsent::OptedOut
        } else {
            AttributionConsent::Granted
        },
        reconnect_base: scope.pick(
            Global::WsReconnectBaseMs,
            connection
                .ws_reconnect_base_ms
                .map(std::time::Duration::from_millis),
            |s| s.venues.reconnect_base(),
        ),
    })
}

/// Every endpoint, in the order a refusal is reported: REST, then streams.
fn endpoints(
    connection: &ConnectionArgs,
    scope: Scope<'_>,
    hosts: HostPolicy,
) -> Result<Endpoints> {
    let url =
        |global, setting, line: &Option<String>, session: fn(&Endpoints) -> Option<String>| {
            scope.url(global, setting, line.as_deref(), hosts, session)
        };
    Ok(Endpoints {
        spot_rest: url(Global::ApiUrl, config::SPOT_URL, &connection.api_url, |e| {
            e.spot_rest.clone()
        })?,
        futures_rest: url(
            Global::FuturesUrl,
            config::FUTURES_URL,
            &connection.futures_url,
            |e| e.futures_rest.clone(),
        )?,
        streams: StreamEndpoints {
            spot: SpotStreamUrls {
                public: url(
                    Global::WsPublicUrl,
                    config::WS_PUBLIC_URL,
                    &connection.ws_public_url,
                    |e| e.streams.spot.public.clone(),
                )?,
                auth: url(
                    Global::WsAuthUrl,
                    config::WS_AUTH_URL,
                    &connection.ws_auth_url,
                    |e| e.streams.spot.auth.clone(),
                )?,
                l3: url(
                    Global::WsL3Url,
                    config::WS_L3_URL,
                    &connection.ws_l3_url,
                    |e| e.streams.spot.l3.clone(),
                )?,
            },
            // The private futures feed authenticates over this socket, so its
            // host override takes the same trusted-host gate as every other URL.
            futures: url(
                Global::WsFuturesUrl,
                config::WS_FUTURES_URL,
                &connection.ws_futures_url,
                |e| e.streams.futures.clone(),
            )?,
        },
    })
}

/// The env tier's pair for `engine`, as clap read it.
fn env_key(connection: &ConnectionArgs, engine: Engine) -> Supplied {
    let (key, secret) = match engine {
        Engine::Spot => (&connection.spot_api_key, &connection.spot_api_secret),
        Engine::Futures => (&connection.futures_api_key, &connection.futures_api_secret),
    };
    Supplied {
        key: key.clone(),
        secret: secret.clone(),
    }
}

fn env_global(engine: Engine) -> Global {
    match engine {
        Engine::Spot => Global::SpotEnvKey,
        Engine::Futures => Global::FuturesEnvKey,
    }
}

/// An empty value, as a plugin host passes for a blank field, is unset.
fn oauth_settings(
    connection: &ConnectionArgs,
    scope: Scope<'_>,
    hosts: HostPolicy,
) -> OAuthSettings {
    let set = |value: &Option<String>| value.clone().filter(|value| !value.is_empty());
    OAuthSettings {
        client_id: scope.pick(
            Global::OauthClientId,
            set(&connection.oauth_client_id),
            |s| s.venues.oauth().client_id.clone(),
        ),
        authorize_url: scope.deferred(
            Global::OauthAuthorizeUrl,
            set(&connection.oauth_authorize_url),
            hosts,
            |venues| &venues.oauth().authorize_url,
        ),
    }
}

fn stream_settings(cli: &GlobalArgs, scope: Scope<'_>) -> StreamSettings {
    let monitor = cli.monitor.monitor.then(|| {
        crate::monitor::MonitorConfig::new(
            cli.monitor.monitor_health_interval,
            cli.monitor.monitor_stale_after,
            cli.monitor.monitor_heartbeat_timeout,
        )
    });
    StreamSettings {
        monitor: scope.pick(Global::Monitor, monitor, |s| s.streaming.monitor.clone()),
    }
}

/// The API secret from its one-shot sources: stdin > file > inline flag.
fn resolve_secret_source(cli: &GlobalArgs) -> Result<Option<SecretString>> {
    Ok(kraken_auth::read_secret(kraken_auth::SecretSource {
        stdin: cli.credentials.api_secret_stdin,
        file: cli.credentials.api_secret_file.clone(),
        inline: cli.credentials.api_secret.clone(),
        inline_flag: "--api-secret",
    })?)
}

/// A REPL line cannot use the stdin or file secret: it would sign with the
/// session's key.
fn repl_line_secret(credentials: &CredentialArgs) -> Result<Option<SecretString>> {
    let refused = match (credentials.api_secret_stdin, &credentials.api_secret_file) {
        (true, _) => "--api-secret-stdin",
        (false, Some(_)) => "--api-secret-file",
        (false, None) => return Ok(credentials.api_secret.clone()),
    };
    Err(errors::KrakenError::Validation(format!(
        "{refused} does not work in kraken-shell. Set KRAKEN_API_KEY and KRAKEN_API_SECRET before \
         you start the shell, or use `auth set`."
    )))
}

/// Which account, which endpoints, and how loud — the one question every
/// kraken product must answer the same way.
#[derive(Debug, clap::Args)]
pub struct ConnectionArgs {
    /// Skip the weekly CLI release check and its update notice.
    #[arg(long, global = true, env = "KRAKEN_NO_UPDATE_CHECK", value_parser = clap::builder::FalseyValueParser::new())]
    pub no_update_check: bool,

    /// Show request/response details on stderr.
    #[arg(short, long, global = true)]
    pub verbose: bool,

    /// Diagnostic log format on stderr [default: json]. JSON (JSONL) is the
    /// machine-parseable default everywhere; use `pretty` (or `compact`) for
    /// interactive work. Independent of `-o`/`--output`, which formats the
    /// command result on stdout. Use `RUST_LOG` (or `-v`) to control the level.
    #[arg(long, value_enum, global = true, env = "KRAKEN_LOG_FORMAT")]
    pub log_format: Option<crate::logging::LogFormat>,

    /// Override Spot API base URL.
    #[arg(long = config::SPOT_URL.flag, global = true, env = config::SPOT_URL.env)]
    pub api_url: Option<String>,

    /// Override Futures API base URL.
    #[arg(long = config::FUTURES_URL.flag, global = true, env = config::FUTURES_URL.env)]
    pub futures_url: Option<String>,

    /// Override public WebSocket URL.
    #[arg(long = config::WS_PUBLIC_URL.flag, global = true, env = config::WS_PUBLIC_URL.env)]
    pub ws_public_url: Option<String>,

    /// Override authenticated WebSocket URL.
    #[arg(long = config::WS_AUTH_URL.flag, global = true, env = config::WS_AUTH_URL.env)]
    pub ws_auth_url: Option<String>,

    /// Override L3 (authenticated) WebSocket URL.
    #[arg(long = config::WS_L3_URL.flag, global = true, env = config::WS_L3_URL.env)]
    pub ws_l3_url: Option<String>,

    /// Override Futures WebSocket URL.
    #[arg(long = config::WS_FUTURES_URL.flag, global = true, env = config::WS_FUTURES_URL.env)]
    pub ws_futures_url: Option<String>,

    /// The OAuth client ID for `auth login`.
    #[arg(long, global = true, env = config::OAUTH_CLIENT_ID_ENV, hide = true)]
    pub oauth_client_id: Option<String>,

    /// Override the Kraken sign-in page that `auth login` opens.
    #[arg(
        long = config::OAUTH_AUTHORIZE_URL.flag,
        global = true,
        env = config::OAUTH_AUTHORIZE_URL.env,
        hide = true
    )]
    pub oauth_authorize_url: Option<String>,

    /// Override the ingest that `kraken feedback` uploads to.
    #[arg(
        long = config::FEEDBACK_ENDPOINT.flag,
        global = true,
        env = config::FEEDBACK_ENDPOINT.env,
        hide = true
    )]
    pub feedback_endpoint: Option<String>,

    /// Base WebSocket reconnect backoff in milliseconds (testing/tuning knob;
    /// compresses the backoff schedule). Defaults to the production schedule.
    /// Zero is rejected: multiplicative backoff has a fixed point at zero, so a
    /// 0 base never escalates and hammers the venue with sub-second dials
    /// forever.
    #[arg(long, global = true, env = "KRAKEN_WS_RECONNECT_BASE_MS", hide = true,
          value_parser = clap::value_parser!(u64).range(1..))]
    pub ws_reconnect_base_ms: Option<u64>,

    // Per-engine credential environment variables. clap owns the env read; the
    // values feed the env tier of the credential precedence in `kraken_auth`. These
    // are hidden because the supported entry points are the env vars themselves
    // and the shared `--api-key`/`--api-secret` flags above — not per-engine
    // flags. Spot and Futures use distinct env vars, which the single shared
    // flag pair cannot express, so they are surfaced as separate fields here.
    /// Spot API key.
    #[arg(
        long = "spot-api-key",
        env = Engine::Spot.env_names().key,
        hide = true,
        global = true
    )]
    pub spot_api_key: Option<SecretString>,

    /// Spot API secret.
    #[arg(
        long = "spot-api-secret",
        env = Engine::Spot.env_names().secret,
        hide = true,
        global = true
    )]
    pub spot_api_secret: Option<SecretString>,

    /// Futures API key.
    #[arg(
        long = "futures-api-key",
        env = Engine::Futures.env_names().key,
        hide = true,
        global = true
    )]
    pub futures_api_key: Option<SecretString>,

    /// Futures API secret.
    #[arg(
        long = "futures-api-secret",
        env = Engine::Futures.env_names().secret,
        hide = true,
        global = true
    )]
    pub futures_api_secret: Option<SecretString>,

    /// OTP (two-factor authentication code).
    #[arg(long, global = true, env = "KRAKEN_OTP", hide_env_values = true)]
    pub otp: Option<SecretString>,

    /// Workspace name. Scopes the paper account, its sessions, and lab
    /// experiments to an isolated `workspaces/<name>/` tree; recorded market
    /// data stays global. Unset (or `default`) uses the flat layout. Must be a
    /// single path-safe segment: letters, digits, '.', '-', or '_' (no '/',
    /// spaces, or '.'/'..').
    #[arg(long, global = true, env = "KRAKEN_WORKSPACE")]
    pub workspace: Option<String>,

    /// DANGEROUS: disable TLS certificate verification for HTTP and WebSocket
    /// connections. Exposes traffic to MITM; for local testing only.
    #[arg(
        long,
        global = true,
        env = config::DANGER_ACCEPT_INVALID_CERTS_ENV,
        num_args = 0..=1,
        default_value_t = false,
        default_missing_value = "true",
        value_parser = parse_danger_toggle,
    )]
    pub danger_accept_invalid_certs: bool,

    /// DANGEROUS: allow non-Kraken hosts in URL overrides (e.g. for test or
    /// self-hosted environments).
    #[arg(
        long,
        global = true,
        env = config::DANGER_ALLOW_ANY_URL_HOST_ENV,
        num_args = 0..=1,
        default_value_t = false,
        default_missing_value = "true",
        value_parser = parse_danger_toggle,
    )]
    pub danger_allow_any_url_host: bool,

    /// Send no command attribution with API requests: no command, product,
    /// mode, invocation, front-end or MCP client header.
    // Takes no value, so it never swallows a positional. Any env value but an
    // empty or false-like one opts out: a privacy opt-out must not fail open.
    #[arg(
        long,
        global = true,
        env = "KRAKEN_NO_ATTRIBUTION",
        value_parser = clap::builder::FalseyValueParser::new(),
    )]
    pub no_attribution: bool,
}

/// Options that only mean something where a human reads the result and can
/// answer a prompt. `kraken-mcp` overrides both, so it does not offer them.
#[derive(Debug, Default, clap::Args)]
pub struct InteractiveArgs {
    /// Output format: table (default) or json.
    #[arg(short, long, value_enum, global = true)]
    pub output: Option<OutputFormat>,

    /// Skip confirmation prompts for destructive operations.
    #[arg(long, alias = "force", global = true)]
    pub yes: bool,
}

/// Stream-reliability reporting for the long-running commands (`ws`,
/// `streamd`, `record`). Only a product that can run one accepts these.
#[derive(Debug, Default, clap::Args)]
pub struct MonitorArgs {
    /// Emit live stream-reliability diagnostics (latency, trade-id gaps,
    /// staleness, throughput, connection health) to stderr while streaming.
    /// Applies to `ws`, `streamd`, and `record`; ignored by other commands.
    #[arg(long, global = true)]
    pub monitor: bool,

    /// Seconds between periodic monitor `health` snapshots (requires
    /// --monitor).
    #[arg(long, global = true, default_value_t = 10, requires = "monitor")]
    pub monitor_health_interval: u64,

    /// Soft alert after this many seconds with no market data (requires
    /// --monitor).
    #[arg(long, global = true, default_value_t = 30, requires = "monitor")]
    pub monitor_stale_after: u64,

    /// Hard alert after this many seconds with no heartbeat — connection-level
    /// liveness (requires --monitor).
    #[arg(long, global = true, default_value_t = 5, requires = "monitor")]
    pub monitor_heartbeat_timeout: u64,
}

/// The flag-tier credential override, and the three mutually exclusive ways to
/// supply the secret.
///
/// `kraken` alone. `--api-secret-stdin` would eat a shell's prompt or a
/// server's protocol channel, and clap's exclusivity cannot span a struct those
/// products do not flatten — so the group travels together. They read
/// credentials from the environment and the stored config instead, which is the
/// recommended path for anything long-running anyway.
#[derive(Debug, Default, clap::Args)]
pub struct CredentialArgs {
    /// API key override (takes precedence over env/config).
    #[arg(long, global = true)]
    pub api_key: Option<SecretString>,

    /// API secret override (prefer --api-secret-stdin for security).
    #[arg(long, global = true)]
    pub api_secret: Option<SecretString>,

    /// Path to file containing API secret (mutually exclusive with --api-secret
    /// and --api-secret-stdin).
    #[arg(long, global = true, conflicts_with_all = ["api_secret", "api_secret_stdin"])]
    pub api_secret_file: Option<std::path::PathBuf>,

    /// Read API secret from stdin (mutually exclusive with --api-secret and
    /// --api-secret-file).
    #[arg(long, global = true, conflicts_with_all = ["api_secret", "api_secret_file"])]
    pub api_secret_stdin: bool,
}

/// Every option the engine reads, as one value.
///
/// The shared core enriched with the layers a product offers: `kraken` has all
/// of them, `kraken-shell` all but the stdin secret, `kraken-mcp` only
/// [`ConnectionArgs`]. A flag a product would ignore is one it never accepts.
#[derive(Debug, clap::Args)]
pub struct GlobalArgs {
    #[command(flatten)]
    pub connection: ConnectionArgs,

    #[command(flatten)]
    pub interactive: InteractiveArgs,

    #[command(flatten)]
    pub monitor: MonitorArgs,

    #[command(flatten)]
    pub credentials: CredentialArgs,
}

impl GlobalArgs {
    /// Enrich the shared options with the layers a product offers. What it
    /// omits stays at its default, which is what "this product does not offer
    /// that flag" means to the engine.
    #[must_use]
    pub fn new(
        connection: ConnectionArgs,
        interactive: InteractiveArgs,
        monitor: MonitorArgs,
    ) -> Self {
        Self {
            connection,
            interactive,
            monitor,
            credentials: CredentialArgs::default(),
        }
    }

    /// The shared options alone — a product that offers no other layer.
    #[must_use]
    pub fn connection_only(connection: ConnectionArgs) -> Self {
        Self::new(
            connection,
            InteractiveArgs::default(),
            MonitorArgs::default(),
        )
    }
}

/// The `kraken` command tree and its global flags.
#[derive(Parser)]
// A bare `about` would print kraken-app's Cargo description, not the product's.
#[command(
    name = "kraken",
    version,
    about = "Kraken CLI: trade, query and manage your Kraken account from the terminal",
    long_about = None
)]
pub struct Cli {
    #[command(flatten)]
    pub globals: GlobalArgs,

    #[command(subcommand)]
    pub command: Option<Command>,
}

impl Cli {
    /// One REPL line and the globals it typed. clap merges a flag and its env
    /// var into one value, so only the line's matches can tell them apart.
    pub fn parse_line<I, T>(args: I) -> std::result::Result<(Self, LineFlags), clap::Error>
    where
        I: IntoIterator<Item = T>,
        T: Into<std::ffi::OsString> + Clone,
    {
        let matches = Self::command().try_get_matches_from(args)?;
        let typed = LineFlags::from_matches(&matches);
        Ok((Self::from_arg_matches(&matches)?, typed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::test_support::test_identity;
    use secrecy::ExposeSecret;

    const SECRET: &str = "c2VjcmV0";

    fn parse(argv: &[&str]) -> Cli {
        Cli::try_parse_from(std::iter::once("kraken").chain(argv.iter().copied()))
            .unwrap_or_else(|e| panic!("{argv:?} does not parse: {e}"))
    }

    /// A one-shot context that reads no stored key and no instance id file.
    fn one_shot(argv: &[&str]) -> Result<AppContext> {
        AppContext::from_cli(&parse(argv), test_identity(), &StoredKeys::default())
    }

    fn session(argv: &[&str]) -> AppContext {
        one_shot(argv).expect("session context resolves")
    }

    fn parse_line(argv: &[&str]) -> (Cli, LineFlags) {
        Cli::parse_line(std::iter::once("kraken").chain(argv.iter().copied()))
            .unwrap_or_else(|e| panic!("{argv:?} does not parse: {e}"))
    }

    #[test]
    fn a_repl_line_refuses_a_secret_source_it_would_ignore() {
        let base = session(&[]);
        for line in [
            ["--api-secret-file", "/x"].as_slice(),
            ["--api-secret-stdin"].as_slice(),
        ] {
            let flag = line[0];
            let (cli, typed) = parse_line(line);
            let Err(err) =
                AppContext::from_cli_with_fallback(&cli, &base, typed, &StoredKeys::default())
            else {
                panic!("{flag} must be refused, not signed with the session's key");
            };
            assert!(
                matches!(err, errors::KrakenError::Validation(_)),
                "got: {err}"
            );
            assert!(err.to_string().contains(flag), "got: {err}");
        }
    }

    #[test]
    fn debug_of_the_parsed_args_redacts_keys_secrets_and_the_otp() {
        // Two lines: `auth set --api-key` overwrites the global flag.
        let global = [
            "--api-key",
            "FLAGKEY",
            "--api-secret",
            "FLAGSECRET",
            "--otp",
            "135790",
            "balance",
        ];
        let auth_set = [
            "auth",
            "set",
            "--api-key",
            "SETKEY",
            "--api-secret",
            "SETSECRET",
        ];
        for (line, values) in [
            (
                global.as_slice(),
                ["FLAGKEY", "FLAGSECRET", "135790"].as_slice(),
            ),
            (auth_set.as_slice(), ["SETKEY", "SETSECRET"].as_slice()),
        ] {
            let cli = parse(line);
            let debug = format!("{:?} {:?}", cli.globals, cli.command);
            for value in values {
                assert!(!debug.contains(value), "{value} leaked: {debug}");
            }
        }
    }

    #[test]
    fn help_does_not_show_the_otp_env_value() {
        let command = <Cli as clap::CommandFactory>::command();
        let otp = command
            .get_arguments()
            .find(|arg| arg.get_id() == "otp")
            .expect("--otp is a global flag");
        assert!(otp.is_hide_env_values_set());
    }

    /// A line as the shell parses it, with what it typed.
    fn typed_line(session: &AppContext, argv: &[&str]) -> AppContext {
        let (cli, typed) = parse_line(argv);
        AppContext::from_cli_with_fallback(&cli, session, typed, &StoredKeys::default())
            .expect("line context resolves")
    }

    /// A line whose `argv` values clap read from the environment: set, but not
    /// typed.
    fn env_line(session: &AppContext, argv: &[&str]) -> AppContext {
        AppContext::from_cli_with_fallback(
            &parse(argv),
            session,
            LineFlags::default(),
            &StoredKeys::default(),
        )
        .expect("line context resolves")
    }

    fn spot_key(ctx: &AppContext) -> String {
        let key = ctx.venues.spot().key().expect("a Spot key");
        key.api_key.expose_secret().to_owned()
    }

    #[test]
    fn a_repl_line_keeps_the_sessions_cert_bypass() {
        let base = session(&["--danger-accept-invalid-certs"]);
        let line = typed_line(&base, &[]);
        assert!(line.venues.tls().accepts_invalid_certs());
    }

    #[test]
    fn a_repl_line_keeps_the_sessions_reconnect_base() {
        let base = session(&["--ws-reconnect-base-ms", "50"]);
        assert_eq!(
            typed_line(&base, &[]).venues.reconnect_base(),
            Some(std::time::Duration::from_millis(50))
        );
    }

    #[test]
    fn a_repl_line_keeps_the_sessions_urls() {
        let base = session(&[
            "--api-url",
            "https://api.kraken.com/session",
            "--futures-url",
            "https://futures.kraken.com/session",
        ]);
        let derived = typed_line(&base, &[]);
        let endpoints = derived.venues.endpoints();
        assert_eq!(
            endpoints.spot_rest.as_deref(),
            Some("https://api.kraken.com/session")
        );
        assert_eq!(
            endpoints.futures_rest.as_deref(),
            Some("https://futures.kraken.com/session")
        );
    }

    #[test]
    fn a_repl_line_keeps_the_sessions_stream_urls() {
        let base = session(&[
            "--ws-public-url",
            "wss://ws.kraken.com/v2",
            "--ws-futures-url",
            "wss://futures.kraken.com/ws/v1",
        ]);
        let derived = typed_line(&base, &[]);
        let streams = &derived.venues.endpoints().streams;
        assert_eq!(
            streams.spot.public.as_deref(),
            Some("wss://ws.kraken.com/v2")
        );
        assert_eq!(
            streams.futures.as_deref(),
            Some("wss://futures.kraken.com/ws/v1")
        );
    }

    #[test]
    fn a_repl_line_keeps_the_sessions_host_bypass() {
        let base = session(&["--danger-allow-any-url-host"]);
        assert_eq!(
            typed_line(&base, &[]).venues.host_policy(),
            HostPolicy::AnyHost
        );
    }

    // The empty client ID pins it unset whatever the environment exports.
    #[test]
    fn a_repl_line_keeps_the_sessions_sign_in_page() {
        let base = session(&[
            "--danger-allow-any-url-host",
            "--oauth-client-id",
            "",
            "--oauth-authorize-url",
            "https://sign-in.example.com/oauth/authorize",
        ]);
        let Err(refused) = typed_line(&base, &[]).venues.login_client() else {
            panic!("only another sign-in page needs a client ID of its own");
        };
        assert!(
            matches!(refused, errors::KrakenError::Config(_)),
            "{refused}"
        );
    }

    #[test]
    fn a_bad_sign_in_page_breaks_only_auth_login() {
        let ctx = one_shot(&[
            "--danger-allow-any-url-host",
            "false",
            "--oauth-authorize-url",
            "https://evil.example.com/oauth/authorize",
        ])
        .expect("every other command still resolves");
        let Err(err) = ctx.venues.login_client() else {
            panic!("an untrusted sign-in page must not resolve");
        };
        assert!(err.to_string().contains("Untrusted URL host"), "got: {err}");
        assert!(
            err.to_string().contains("--oauth-authorize-url"),
            "got: {err}"
        );
    }

    #[test]
    fn a_bad_feedback_endpoint_breaks_only_feedback() {
        let ctx = one_shot(&[
            "--danger-allow-any-url-host",
            "false",
            "--feedback-endpoint",
            "https://evil.example.com/v1/feedback",
        ])
        .expect("every other command still resolves");
        let Err(err) = ctx.venues.feedback() else {
            panic!("an untrusted feedback host must not resolve");
        };
        assert!(err.to_string().contains("Untrusted URL host"), "got: {err}");
    }

    #[test]
    fn a_repl_line_overrides_the_sessions_url() {
        let base = session(&[]);
        let derived = typed_line(&base, &["--api-url", "https://api.kraken.com/x"]);
        assert_eq!(
            derived.venues.endpoints().spot_rest.as_deref(),
            Some("https://api.kraken.com/x")
        );
    }

    #[test]
    fn an_env_url_never_overrides_the_sessions_api_url() {
        let base = session(&["--api-url", "https://api.kraken.com/session"]);
        let derived = env_line(&base, &["--api-url", "https://api.kraken.com/env"]);
        assert_eq!(
            derived.venues.endpoints().spot_rest.as_deref(),
            Some("https://api.kraken.com/session")
        );
    }

    #[test]
    fn an_env_otp_never_overrides_the_sessions_otp() {
        let base = session(&["--api-key", "k", "--api-secret", SECRET, "--otp", "111111"]);
        let derived = env_line(&base, &["--otp", "222222"]);
        let otp = derived.venues.spot().otp().expect("the session's OTP");
        assert_eq!(otp.expose_secret(), "111111");
    }

    /// A stored key is read again on every line, so only the session's OTP can
    /// reach the line's account.
    #[test]
    fn a_line_signing_with_a_stored_key_keeps_the_sessions_otp() {
        let mut auth = kraken_auth::StoredAuth::default();
        auth.set_own(kraken_auth::KeyPair::new("own-key", SECRET));
        let stored = StoredKeys::from(auth);
        let base = AppContext::from_cli(&parse(&["--otp", "111111"]), test_identity(), &stored)
            .expect("session context resolves");
        let (cli, typed) = parse_line(&[]);
        let line = AppContext::from_cli_with_fallback(&cli, &base, typed, &stored)
            .expect("line context resolves");
        let otp = line.venues.spot().otp().expect("the session's OTP");
        assert_eq!(otp.expose_secret(), "111111");
    }

    #[test]
    fn an_env_key_never_overrides_the_sessions_api_key() {
        let base = session(&["--api-key", "session-key", "--api-secret", SECRET]);
        let derived = env_line(
            &base,
            &["--spot-api-key", "env-key", "--spot-api-secret", SECRET],
        );
        assert_eq!(spot_key(&derived), "session-key");
    }

    #[test]
    fn a_typed_key_overrides_the_sessions() {
        let base = session(&["--api-key", "session-key", "--api-secret", SECRET]);
        let derived = typed_line(&base, &["--api-key", "line-key", "--api-secret", SECRET]);
        assert_eq!(spot_key(&derived), "line-key");
    }

    #[test]
    fn a_global_typed_after_the_command_is_typed() {
        let (_, typed) = parse_line(&["balance", "--api-url", "https://api.kraken.com"]);
        assert!(typed.contains(Global::ApiUrl));
        assert!(!typed.contains(Global::Workspace));
    }

    #[test]
    fn typing_half_an_env_pair_types_the_pair() {
        let (_, typed) = parse_line(&["--spot-api-key", "k"]);
        assert!(typed.contains(Global::SpotEnvKey));
    }

    // A renamed flag would otherwise never count as typed, and the session
    // would silently win over it.
    #[test]
    fn every_inherited_global_names_a_global_argument() {
        let command = Cli::command();
        for global in Global::iter() {
            for id in global.arg_ids() {
                let arg = command
                    .get_arguments()
                    .find(|arg| arg.get_id() == *id)
                    .unwrap_or_else(|| panic!("{global:?} names no argument {id}"));
                assert!(arg.is_global_set(), "{id} is not global");
            }
        }
    }

    // An opt-out that took a value would read the pair as it, and stay off.
    #[test]
    fn the_attribution_opt_out_leaves_the_next_argument_alone() {
        let cli = parse(&["ticker", "--no-attribution", "BTCUSD"]);
        assert!(cli.globals.connection.no_attribution);
    }

    // A privacy opt-out holds for the session, and every line names the shell.
    #[test]
    fn a_repl_line_keeps_the_sessions_opt_out_and_front_end() {
        let base = session(&["--no-attribution"]).for_shell();
        let derived = typed_line(&base, &[]);
        assert!(derived.venues.attribution().is_opted_out());
        assert_eq!(derived.front_end, FrontEnd::Shell);
    }

    #[test]
    fn futures_ws_url_override_rejects_untrusted_host() {
        // The explicit `false` pins the toggle regardless of the ambient
        // environment, which may export it.
        let Err(err) = one_shot(&[
            "--danger-allow-any-url-host",
            "false",
            "--ws-futures-url",
            "wss://evil.example.com/ws/v1",
        ]) else {
            panic!("untrusted futures WS host must not resolve");
        };
        assert!(err.to_string().contains("Untrusted URL host"), "got: {err}");
        assert!(err.to_string().contains("--ws-futures-url"), "got: {err}");
    }

    // A signed request must never reach the feedback ingest.
    #[test]
    fn the_feedback_host_is_refused_as_an_api_url() {
        let Err(err) = one_shot(&[
            "--danger-allow-any-url-host",
            "false",
            "--api-url",
            "https://cli-feedback.kraken.com",
        ]) else {
            panic!("the feedback host must not resolve as an API URL");
        };
        assert!(err.to_string().contains("Untrusted URL host"), "got: {err}");
    }

    /// An exported-but-empty `KRAKEN_WORKSPACE` and the reserved `default`
    /// address the real account, not an invalid name.
    #[test]
    fn a_blank_or_default_workspace_addresses_the_real_account() {
        for workspace in ["", "   ", "\t\n", "default"] {
            let ctx = one_shot(&["--workspace", workspace]).expect("the context resolves");
            assert_eq!(ctx.workspace, None, "{workspace:?}");
        }
    }

    /// One `--api-key`/`--api-secret` pair is the key of both venues.
    #[test]
    fn a_flag_pair_signs_both_venues() {
        let ctx = session(&["--api-key", "k", "--api-secret", SECRET]);
        for key in [ctx.venues.spot().key(), ctx.venues.futures().key()] {
            let key = key.expect("the flag pair");
            assert_eq!(key.api_key.expose_secret(), "k");
            assert_eq!(key.source, kraken_auth::CredentialSource::Flag);
        }
    }
}
