//! The `status` channel: the engine's identity and health, pushed unsolicited
//! on every (re)connect and then as an update about every 10 s.
//!
//! Source: <https://docs.kraken.com/api/docs/websocket-v2/status>. Timestamps
//! are RFC 3339 strings in UTC, kept as sent.

use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;
use strum::Display;

/// One `status` entry.
///
/// No `deny_unknown_fields`: an extensible inbound payload — a field Kraken
/// adds later is ignored rather than failing the decode, which would drop every
/// frame on the channel.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatusData {
    pub api_version: String,
    /// Sent on connect only: the updates about every 10 s leave it out (live,
    /// 2026-11-19), though the docs do not mark it optional.
    pub connection_id: Option<u64>,
    pub system: SystemStatus,
    pub version: String,
    /// Present, with `emergency`, only where Kraken runs its maintenance
    /// integration; empty when nothing is scheduled.
    pub upcoming_maintenance: Option<Vec<Maintenance>>,
    pub emergency: Option<Vec<Emergency>>,
    /// Wire fields outside the pinned schema, preserved verbatim (see
    /// [`ExtraFields`](super::ExtraFields)).
    #[serde(flatten)]
    pub extra: super::ExtraFields,
}

impl StatusData {
    /// Whether any channel-local enum field decoded through its `Unknown`
    /// fallback.
    pub(crate) fn has_unknown_vocabulary(&self) -> bool {
        self.system == SystemStatus::Unknown
            || self
                .upcoming_maintenance
                .iter()
                .flatten()
                .any(Maintenance::has_unknown_vocabulary)
            || self
                .emergency
                .iter()
                .flatten()
                .any(Emergency::has_unknown_vocabulary)
    }
}

/// A scheduled maintenance window. Every documented key is required, the
/// nullable ones too, so drift fails loud.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Maintenance {
    pub event_id: u64,
    pub title: String,
    pub expected_start_utc: String,
    /// Null when the end is unknown.
    #[serde(deserialize_with = "Option::deserialize")]
    pub expected_end_utc: Option<String>,
    /// Counts down; 0 once the window has started. The docs say integer.
    pub time_to_start_s: i64,
    pub phase: MaintenancePhase,
    pub affected_services: Vec<Service>,
    pub order_submission: OrderSubmission,
    pub recommended_action: RecommendedAction,
    /// Null when no cancel deadline applies.
    #[serde(deserialize_with = "Option::deserialize")]
    pub cancel_before_utc: Option<String>,
    /// Empty when there is no status page.
    pub source_url: String,
    /// Wire fields outside the pinned schema, preserved verbatim (see
    /// [`ExtraFields`](super::ExtraFields)).
    #[serde(flatten)]
    pub extra: super::ExtraFields,
}

impl Maintenance {
    fn has_unknown_vocabulary(&self) -> bool {
        self.phase == MaintenancePhase::Unknown
            || self.order_submission == OrderSubmission::Unknown
            || self.recommended_action == RecommendedAction::Unknown
            || self.affected_services.contains(&Service::Unknown)
    }
}

/// An unplanned incident that affects services now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Emergency {
    pub event_id: u64,
    pub title: String,
    pub incident_status: IncidentStatus,
    pub impact: Impact,
    pub affected_services: Vec<Service>,
    pub started_at_utc: String,
    pub next_steps: Vec<NextStep>,
    /// Empty when there is no incident page.
    pub source_url: String,
    /// Wire fields outside the pinned schema, preserved verbatim (see
    /// [`ExtraFields`](super::ExtraFields)).
    #[serde(flatten)]
    pub extra: super::ExtraFields,
}

impl Emergency {
    fn has_unknown_vocabulary(&self) -> bool {
        self.incident_status == IncidentStatus::Unknown
            || self.impact == Impact::Unknown
            || self.affected_services.contains(&Service::Unknown)
            || self.next_steps.iter().any(NextStep::has_unknown_vocabulary)
    }
}

/// An expected recovery step of an [`Emergency`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextStep {
    pub applies_to: Vec<Service>,
    #[serde(rename = "type")]
    pub kind: NextStepKind,
    pub expected_at_utc: String,
    /// Wire fields outside the pinned schema, preserved verbatim (see
    /// [`ExtraFields`](super::ExtraFields)).
    #[serde(flatten)]
    pub extra: super::ExtraFields,
}

impl NextStep {
    fn has_unknown_vocabulary(&self) -> bool {
        self.kind == NextStepKind::Unknown || self.applies_to.contains(&Service::Unknown)
    }
}

/// How close a [`Maintenance`] window is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Display)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
#[non_exhaustive]
pub enum MaintenancePhase {
    Announced,
    #[serde(rename = "reminder_24h")]
    #[strum(serialize = "reminder_24h")]
    Reminder24h,
    #[serde(rename = "approaching_30m")]
    #[strum(serialize = "approaching_30m")]
    Approaching30m,
    #[serde(rename = "imminent_5m")]
    #[strum(serialize = "imminent_5m")]
    Imminent5m,
    #[serde(rename = "final_warning_30s")]
    #[strum(serialize = "final_warning_30s")]
    FinalWarning30s,
    Unspecified,
    /// Vocabulary Kraken adds later; re-serializes as `"unknown"`, not the
    /// original token.
    #[serde(other)]
    Unknown,
}

/// A service that a [`Maintenance`] window or an [`Emergency`] affects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Display)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
#[non_exhaustive]
pub enum Service {
    SpotWs,
    SpotRest,
    SpotFix,
    SpotTrading,
    FuturesWs,
    FuturesRest,
    FuturesFix,
    FuturesTrading,
    All,
    Unspecified,
    /// Vocabulary Kraken adds later; re-serializes as `"unknown"`, not the
    /// original token.
    #[serde(other)]
    Unknown,
}

/// Whether Kraken takes new orders during a [`Maintenance`] window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Display)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
#[non_exhaustive]
pub enum OrderSubmission {
    Allowed,
    Discouraged,
    Blocked,
    Unspecified,
    /// Vocabulary Kraken adds later; re-serializes as `"unknown"`, not the
    /// original token.
    #[serde(other)]
    Unknown,
}

/// What Kraken advises a client to do before a [`Maintenance`] window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Display)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
#[non_exhaustive]
pub enum RecommendedAction {
    Continue,
    ReduceActivity,
    CancelOpenOrders,
    StopNewOrders,
    DisconnectAndWait,
    Unspecified,
    /// Vocabulary Kraken adds later; re-serializes as `"unknown"`, not the
    /// original token.
    #[serde(other)]
    Unknown,
}

/// The state of an [`Emergency`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Display)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
#[non_exhaustive]
pub enum IncidentStatus {
    Investigating,
    Identified,
    Monitoring,
    Unspecified,
    /// Vocabulary Kraken adds later; re-serializes as `"unknown"`, not the
    /// original token.
    #[serde(other)]
    Unknown,
}

/// How much an [`Emergency`] affects services.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Display)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
#[non_exhaustive]
pub enum Impact {
    None,
    Minor,
    Major,
    Critical,
    Unspecified,
    /// Vocabulary Kraken adds later; re-serializes as `"unknown"`, not the
    /// original token.
    #[serde(other)]
    Unknown,
}

/// The kind of a [`NextStep`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Display)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
#[non_exhaustive]
pub enum NextStepKind {
    ExpectedRestart,
    ExpectedCancelOnly,
    ExpectedPostOnly,
    ExpectedOnline,
    Unspecified,
    /// Vocabulary Kraken adds later; re-serializes as `"unknown"`, not the
    /// original token.
    #[serde(other)]
    Unknown,
}

/// The trading engine's operating mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Display)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
#[non_exhaustive]
pub enum SystemStatus {
    Online,
    Maintenance,
    CancelOnly,
    PostOnly,
    LimitOnly,
    /// Vocabulary Kraken adds later; re-serializes as `"unknown"`, not the
    /// original token.
    #[serde(other)]
    Unknown,
}
