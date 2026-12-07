//! The model line this process speaks to, plus the write requests a browser
//! may send. Layer L3.
//!
//! The read shape deliberately carries a snapshot instead of discovering one:
//! reading `config.json`, the subscription catalogue and the token file belongs
//! to `agent-evolution-cli`, and the HTTP crate must not grow a provider or a secret
//! store. The CLI builds [`Report`] once at startup; `GET /api/providers` only
//! serialises what it was handed. Writes go through the [`Admin`] trait; the
//! implementation owns both files and the HTTP crate only maps errors to status
//! codes.
//!
//! Two rules keep the answer honest:
//!
//! 1. **No secret leaves the process.** `credential` says *where* a credential
//!    was found (`token-file`, `environment`, `missing`), never its value. A
//!    token path or an environment variable name is not included either. Write
//!    responses never carry a key or a token.
//! 2. **A snapshot is labelled as one.** `note` says the report describes the
//!    process at startup; a config edit is not reflected until the next start.
//!    A successful write therefore says `restartRequired: true`.

use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// One stored account inside a built-in line. `id` is empty for the historical
/// default account; `label` is for display only.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub label: String,
    pub active: bool,
}

/// One built-in subscription line the operator could choose.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Line {
    /// Canonical id, as `config.provider` spells it.
    pub id: String,
    /// Human label from the subscription catalogue.
    pub label: String,
    /// Wire dialect: `openai`, `anthropic`, `responses` or `codex`.
    pub api: String,
    /// Endpoint authority, or empty when the token or environment names it.
    pub endpoint: String,
    /// `oauth`, `api-key` or `workbuddy`.
    pub auth: String,
    /// True when this is the line the process started with.
    pub active: bool,
    /// Stored accounts for this line, default first. Empty when no account has a
    /// readable token or when `oauth.tokenFile` disables account separation.
    #[serde(default)]
    pub accounts: Vec<Account>,
}

/// One ordered fallback route from `config.fallback`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Route {
    /// The operator's label; it is what appears in an error.
    pub name: String,
    /// The line this route speaks to; empty reuses the primary.
    pub provider: String,
    /// The model this route asks for; empty reuses the request's model.
    pub model: String,
    /// Endpoint authority, or empty when it inherits the primary.
    pub endpoint: String,
    /// `api-key` when the route names its own environment variable, otherwise
    /// `primary`.
    pub auth: String,
    /// `environment`, `token-file`, `missing` or `inherited`.
    pub credential: String,
}

/// `GET /api/providers`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    /// False when this server was embedded without a provider snapshot. The
    /// route still answers 200: "this process cannot describe its line" is a
    /// fact, not a missing endpoint.
    pub available: bool,
    /// Canonical provider id, or `openai` when the default dialect is in force.
    pub provider: String,
    /// Active account id inside `provider`; empty is the default account.
    #[serde(default)]
    pub account: String,
    /// False when `oauth.tokenFile` makes all accounts share one file.
    #[serde(default)]
    pub account_separated: bool,
    /// Human label for `provider`.
    pub label: String,
    /// The model the process will ask for.
    pub model: String,
    /// Wire dialect.
    pub api: String,
    /// Endpoint authority; empty when the environment or a token names it.
    pub endpoint: String,
    /// Authentication kind for the primary line.
    pub auth: String,
    /// Where a credential was found, never the credential itself.
    pub credential: String,
    /// Declared context window in tokens; zero means unknown.
    pub context_window_tokens: u64,
    /// `maxOutputTokens`; zero leaves the provider default in place.
    pub max_output_tokens: i64,
    /// Ordered backups, in the order they are tried.
    pub fallback: Vec<Route>,
    /// Every built-in line in catalogue order.
    pub lines: Vec<Line>,
    /// One sentence about the snapshot's age and what it cannot answer.
    pub note: String,
}

/// What a successful write changed on disk. It does not claim the running
/// process changed its client: `restartRequired` is always true for this
/// server, because a provider is built once at startup.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mutation {
    pub provider: String,
    #[serde(default)]
    pub account: String,
    pub label: String,
    pub model: String,
    pub restart_required: bool,
    pub message: String,
}

/// `POST /api/providers/select`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectRequest {
    pub provider: String,
    /// Empty selects the historical default account.
    #[serde(default)]
    pub account: String,
    /// Empty keeps the configured model.
    #[serde(default)]
    pub model: String,
}

/// `POST /api/providers/key`. The key is request-only: it is never serialised
/// back, logged, or included in an error.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyRequest {
    pub provider: String,
    /// Empty writes the historical default account.
    #[serde(default)]
    pub account: String,
    #[serde(default)]
    pub key: String,
    /// Empty keeps the configured model.
    #[serde(default)]
    pub model: String,
}

/// `POST /api/providers/oauth`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OAuthRequest {
    pub provider: String,
    /// Empty logs into the historical default account.
    #[serde(default)]
    pub account: String,
}

/// The handle a browser polls after `POST /api/providers/oauth`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OAuthStart {
    pub id: String,
    pub provider: String,
    #[serde(default)]
    pub account: String,
    pub state: String,
}

/// `GET /api/providers/oauth/{id}`. `url` and `code` are instructions for the
/// operator, never credentials. `message` is the one line to show when the
/// state is `failed` or `done`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OAuthStatus {
    pub id: String,
    pub provider: String,
    #[serde(default)]
    pub account: String,
    pub state: String,
    pub url: String,
    pub code: String,
    pub message: String,
}

/// `POST /api/providers/probe`. The probe is a real, bounded request to the
/// selected line: `provider`/`account` empty use the running snapshot, and
/// `model` empty uses the configured model. It never writes config and never
/// returns a credential.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeRequest {
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub account: String,
    #[serde(default)]
    pub model: String,
}

/// The result of one probe. A transport or upstream failure is still `200`
/// with `ok:false`: "the line answered with 401" is a fact about the line, not
/// a failure of the probe endpoint. `status` is the upstream HTTP status when
/// there was one, zero when the request never reached an HTTP response.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeReply {
    pub ok: bool,
    pub provider: String,
    #[serde(default)]
    pub account: String,
    pub model: String,
    pub status: i32,
    pub latency_ms: u64,
    pub message: String,
}

/// Why a provider write could not be performed. The server maps these onto
/// HTTP statuses; the CLI never decides a status code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdminErrorKind {
    BadRequest,
    Conflict,
    NotFound,
    Unavailable,
    Internal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdminError {
    pub kind: AdminErrorKind,
    pub message: String,
}

impl AdminError {
    pub fn bad(message: impl Into<String>) -> Self {
        Self {
            kind: AdminErrorKind::BadRequest,
            message: message.into(),
        }
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self {
            kind: AdminErrorKind::Conflict,
            message: message.into(),
        }
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self {
            kind: AdminErrorKind::NotFound,
            message: message.into(),
        }
    }

    pub fn unavailable(message: impl Into<String>) -> Self {
        Self {
            kind: AdminErrorKind::Unavailable,
            message: message.into(),
        }
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self {
            kind: AdminErrorKind::Internal,
            message: message.into(),
        }
    }
}

/// The write half of the provider panel. Implemented by `agent-evolution-cli`, which is
/// the only crate that may read `config.json` or the token file. The server
/// stays a wire adapter: it validates HTTP shape and maps errors, then hands the
/// request to this trait.
pub trait Admin: Send + Sync {
    fn select(&self, request: SelectRequest) -> Result<Mutation, AdminError>;
    fn set_key(&self, request: KeyRequest) -> Result<Mutation, AdminError>;
    fn begin_oauth(&self, request: OAuthRequest) -> Result<OAuthStart, AdminError>;
    fn oauth_status(&self, id: &str) -> Result<OAuthStatus, AdminError>;
    /// Make one small real request to a line and report what the upstream said.
    /// The implementation must not echo a key, token or provider body.
    fn probe(&self, request: ProbeRequest) -> Result<ProbeReply, AdminError>;
}

/// A shared handle stored on the server options. `None` is a server embedded
/// without a CLI; the write routes answer 501 instead of pretending to write.
pub type AdminHandle = Arc<dyn Admin>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_report_names_the_snapshot_and_does_not_claim_a_line() {
        let json = serde_json::to_string(&Report::default()).expect("encode");
        for key in [
            "available",
            "provider",
            "label",
            "model",
            "api",
            "endpoint",
            "auth",
            "credential",
            "contextWindowTokens",
            "maxOutputTokens",
            "fallback",
            "lines",
            "note",
        ] {
            assert!(
                json.contains(&format!("\"{key}\"")),
                "missing {key}: {json}"
            );
        }
    }

    #[test]
    fn a_line_marks_itself_active_without_carrying_a_key() {
        let line = Line {
            id: "anthropic".into(),
            label: "Claude subscription".into(),
            api: "anthropic".into(),
            endpoint: "api.anthropic.com".into(),
            auth: "oauth".into(),
            active: true,
            accounts: Vec::new(),
        };
        let json = serde_json::to_string(&line).expect("encode");
        assert!(json.contains("\"active\":true"));
        assert!(!json.contains("token"));
        assert!(!json.contains("secret"));
    }
}
