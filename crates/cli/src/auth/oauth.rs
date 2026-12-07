//! OAuth 2.0 login for providers that issue bearer access tokens.
//!
//! Two flows are supported, both configured by the operator rather than by a
//! vendor name: RFC 8628 device authorization (`deviceAuthorizationUrl`) and
//! loopback authorization-code + PKCE (`authorizeUrl`). A `preset` fills the
//! public client registration for known subscriptions; without one the operator
//! registers an application and fills the section. GitHub Copilot adds a second
//! token exchange on top of its device flow, and Anthropic's copy-code flow is
//! reachable through `--manual-code`.
//!
//! Tokens live in `<dataDir>/oauth/<canonical-line>.json`, one file per built-in line;
//! an explicit `oauth.tokenFile` still names a single file. The file holds the
//! refresh token, so it is written atomically and, on Unix, mode 0600. A legacy
//! `<dataDir>/oauth.json` is read only when its recorded preset matches the
//! active line, so an old single-file login keeps working without becoming a
//! credential another line can borrow. The access token is refreshed lazily by
//! [`token_source`], which is called once per LLM request: a long-lived
//! `agent-evolution web` process does not pin an expired token.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use agent_evolution_config::{Config, OAuthConfig};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{EXIT_FAILURE, EXIT_OK, EXIT_USAGE};

const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
const CALLBACK_TIMEOUT: Duration = Duration::from_secs(300);
const TOKEN_TIMEOUT: Duration = Duration::from_secs(30);
/// Refresh five minutes before the reported expiry so a token cannot die
/// between the expiry check and the provider receiving the request.
const REFRESH_SKEW_SECS: i64 = 5 * 60;
const DPAPI_MAGIC: &[u8] = b"AGENT_EVOLUTION-DPAPI-1\n";
const CHATGPT_AUTH_CLAIM: &str = "https://api.openai.com/auth";
/// GitHub Copilot names an account host in the short-lived token's `proxy-ep`
/// parameter. This is the documented individual fallback when it does not.
const COPILOT_FALLBACK_BASE: &str = "https://api.individual.githubcopilot.com";
const COPILOT_UA: &str = "GitHubCopilotChat/0.35.0";
const COPILOT_EDITOR: &str = "vscode/1.107.0";
const COPILOT_PLUGIN: &str = "copilot-chat/0.35.0";
/// Anthropic's copy-code flow redirects to a page the CLI never owns; the user
/// copies the resulting `code#state` back into the terminal.
const ANTHROPIC_MANUAL_REDIRECT: &str = "https://platform.claude.com/oauth/code/callback";
/// WorkBuddy / CodeBuddy subscription backend. Its browser authorization is a
/// state + poll pair, not RFC 8628; the CLI presents the CodeBuddy identity.
const WORKBUDDY_CN_BACKEND: &str = "https://copilot.tencent.com";
const WORKBUDDY_CN_DOMAIN: &str = "www.codebuddy.cn";
const WORKBUDDY_INTL_BACKEND: &str = "https://www.workbuddy.ai";
const WORKBUDDY_INTL_DOMAIN: &str = "www.workbuddy.ai";
const WORKBUDDY_UA: &str = "CLI/2.63.2 CodeBuddy/2.63.2";
const WORKBUDDY_POLL_INTERVAL: Duration = Duration::from_millis(1500);
const WORKBUDDY_LOGIN_TIMEOUT: Duration = Duration::from_secs(300);
/// ZCode's CLI OAuth control plane. It is not RFC 6749: `init` returns a flow
/// id and an authorize URL, and `poll` returns the provider's own token block
/// once the browser has approved the flow.
const GLM_OAUTH_BASE: &str = "https://zcode.z.ai/api/v1";
const GLM_CN_BUSINESS: &str = "https://bigmodel.cn";
const GLM_INTL_BUSINESS: &str = "https://api.z.ai";
/// The key this CLI creates on the account. It is deliberately different from
/// DSH's `dsh-glm-coding-plan` so the two clients do not rotate each other's
/// key.
const GLM_KEY_NAME: &str = "agent-evolution-glm-coding-plan";
const GLM_LOGIN_TIMEOUT: Duration = Duration::from_secs(300);

/// The on-disk token. `expiresAt` is Unix seconds; zero means the provider did
/// not say, so the token is used until the provider rejects it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StoredToken {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: i64,
    pub token_type: String,
    pub scope: String,
    /// Which subscription preset issued this token. Empty for a custom client.
    pub preset: String,
    /// OpenAI's `chatgpt_account_id` claim, used as a request header.
    pub account_id: String,
    /// The OAuth client id that issued the token. OpenAI's ChatGPT dynamic
    /// registration returns a per-login client id, so it must travel with the
    /// refresh token.
    pub client_id: String,
    /// Provider-specific API base carried by the token. GitHub Copilot's
    /// short-lived token names the account's API host in `proxy-ep`; an empty
    /// value means the provider default.
    #[serde(default)]
    pub base_url: String,
    /// WorkBuddy's auth domain (for example `www.codebuddy.cn`). Empty for
    /// every other preset.
    #[serde(default)]
    pub domain: String,
    /// WorkBuddy's deployment root (for example `https://copilot.tencent.com`).
    /// `base_url` is this root plus the `/v2` chat prefix.
    #[serde(default)]
    pub backend: String,
}

/// Resolve the writable token path and the optional legacy fallback.
///
/// A built-in line gets its own file under `<dataDir>/oauth/`; a custom OAuth
/// client keeps the historical `<dataDir>/oauth.json` because it has no stable
/// line id. An explicit `oauth.tokenFile` is an exact single-file override and
/// deliberately disables the per-line fallback.
fn token_paths(cfg: &Config, oauth: &OAuthConfig) -> (PathBuf, Option<PathBuf>) {
    let data_dir = Path::new(&cfg.data_dir);
    let explicit = oauth.token_file.trim();
    if !explicit.is_empty() {
        let named = PathBuf::from(explicit);
        let path = if named.is_absolute() {
            named
        } else {
            data_dir.join(named)
        };
        return (path, None);
    }
    if let Some(line) = agent_evolution_config::subscription::find(&oauth.preset_name()) {
        let account = oauth.account.trim();
        let file = if account.is_empty() {
            format!("{}.json", line.id)
        } else {
            format!("{}.{}.json", line.id, account)
        };
        let own = data_dir.join("oauth").join(file);
        let legacy = if account.is_empty() {
            Some(data_dir.join("oauth.json"))
        } else {
            None
        };
        return (own, legacy);
    }
    (data_dir.join("oauth.json"), None)
}

/// A resolved OAuth client: config plus where its token lives.
#[derive(Clone)]
pub struct Runtime {
    config: OAuthConfig,
    /// The file this runtime writes. For a built-in line this is
    /// `<dataDir>/oauth/<canonical-line>.json`; `oauth.tokenFile` overrides it.
    token_file: PathBuf,
    /// The pre-multi-line `<dataDir>/oauth.json`. It is a read-only fallback
    /// for the same preset, never a second writable location.
    legacy_file: Option<PathBuf>,
    ca_file: Option<PathBuf>,
    /// Serializes refresh inside this process. `agent-evolution web` serves one thread per
    /// connection, and a rotating provider rejects two refreshes with the same
    /// old refresh token. The lock is per `Runtime`, and every clone shares it.
    refresh_lock: Arc<Mutex<()>>,
}

impl Runtime {
    /// `None` when OAuth is not configured, so callers keep API-key behaviour.
    pub fn from_config(cfg: &Config) -> Option<Self> {
        if !cfg.oauth.is_configured() {
            return None;
        }
        let oauth = cfg.oauth.resolved();
        let (token_file, legacy_file) = token_paths(cfg, &oauth);
        Some(Self {
            config: oauth,
            token_file,
            legacy_file,
            ca_file: cfg.ca_file.as_deref().map(PathBuf::from),
            refresh_lock: Arc::new(Mutex::new(())),
        })
    }

    pub fn preset(&self) -> String {
        self.config.preset_name()
    }

    /// The account name inside the configured line; empty is the default.
    pub fn account(&self) -> &str {
        self.config.account.trim()
    }

    /// The catalog entry this runtime was configured from.
    pub fn line(&self) -> Option<&'static agent_evolution_config::subscription::SubscriptionLine> {
        agent_evolution_config::subscription::find(&self.preset())
    }

    /// The token file an operator should see: the line's own file, or the
    /// matching legacy file while the line has not been written since the
    /// migration. A foreign legacy file is never reported as this line's.
    pub fn token_file(&self) -> &Path {
        if self.token_file.exists() {
            return &self.token_file;
        }
        if let Some(legacy) = &self.legacy_file {
            if let Ok(Some(token)) = self.read_token_file(legacy) {
                if self.token_matches_preset(&token) {
                    return legacy;
                }
            }
        }
        &self.token_file
    }

    /// The access token for one request, refreshing first when it is about to
    /// expire. The token provider runs inside the LLM send path, so a failure
    /// here becomes a provider error rather than a process abort.
    pub fn access_token(&self) -> std::result::Result<String, String> {
        // Re-check the file after taking the lock: another thread may have
        // refreshed while this one was waiting.
        let _guard = self
            .refresh_lock
            .lock()
            .map_err(|_| "oauth token lock poisoned".to_string())?;
        // The process mutex makes this cheap; the file lock makes it correct
        // across `agent-evolution web`, `agent-evolution chat`, and any other process sharing the
        // same data directory.
        let _file_lock = self.lock_token()?;
        let mut token = self.load_token()?;
        let now = unix_now();
        if token.access_token.is_empty() {
            return Err(format!(
                "not logged in; run `agent-evolution auth login` (token file {})",
                self.token_file().display()
            ));
        }
        // The file is the last word on which line a credential belongs to.
        // Config can be edited by another process between a switch's check and
        // its rename; refusing here means that race cannot send one line's
        // bearer to another line's host.
        let token_preset = token.preset.trim();
        if agent_evolution_config::subscription::canonical_alias(&token_preset.to_ascii_lowercase())
            != agent_evolution_config::subscription::canonical_alias(
                &self.preset().to_ascii_lowercase(),
            )
        {
            return Err(format!(
                "the token in {} belongs to {:?}, not {:?}; log in or write a key for this line",
                self.token_file().display(),
                token_preset,
                self.preset()
            ));
        }
        if token.expires_at > 0 && token.expires_at <= now + 60 {
            if token.refresh_token.is_empty() {
                return Err(
                    "access token expired and no refresh token was stored; run `agent-evolution auth login`"
                        .to_string(),
                );
            }
            token = self.refresh(&token.refresh_token, &token)?;
            self.write_token(&token)?;
        }
        Ok(token.access_token)
    }

    /// The API base the stored access token belongs to. Copilot's token names
    /// an account-specific host; every other preset uses the operator's
    /// `baseUrl` and never calls this.
    pub fn base_url(&self) -> std::result::Result<String, String> {
        let token = self.load_token()?;
        if !token.base_url.trim().is_empty() {
            return Ok(token.base_url.trim().to_string());
        }
        if self.preset() == "github-copilot" {
            return Ok(COPILOT_FALLBACK_BASE.to_string());
        }
        if self.preset() == "workbuddy" {
            let backend = if token
                .domain
                .trim()
                .eq_ignore_ascii_case(WORKBUDDY_INTL_DOMAIN)
            {
                WORKBUDDY_INTL_BACKEND
            } else {
                WORKBUDDY_CN_BACKEND
            };
            return Ok(format!("{backend}/v2"));
        }
        Ok(String::new())
    }

    fn load_token(&self) -> std::result::Result<StoredToken, String> {
        if let Some(token) = self.read_token_file(&self.token_file)? {
            return Ok(token);
        }
        if let Some(legacy) = &self.legacy_file {
            if let Some(token) = self.read_token_file(legacy)? {
                // The old single file may belong to another line. Only its
                // recorded preset can make it this runtime's credential; a
                // foreign token is ignored rather than reported as ours.
                if self.token_matches_preset(&token) {
                    return Ok(token);
                }
            }
        }
        Ok(StoredToken::default())
    }

    fn read_token_file(&self, path: &Path) -> std::result::Result<Option<StoredToken>, String> {
        match fs::read(path) {
            Ok(bytes) => {
                let bytes = unprotect(&bytes, path)?;
                let token = serde_json::from_slice(&bytes)
                    .map_err(|err| format!("read {}: {err}", path.display()))?;
                Ok(Some(token))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(format!("read {}: {err}", path.display())),
        }
    }

    fn token_matches_preset(&self, token: &StoredToken) -> bool {
        let token_preset = token.preset.trim().to_ascii_lowercase();
        let wanted = self.preset();
        if token_preset.is_empty() {
            return wanted.is_empty();
        }
        agent_evolution_config::subscription::canonical_alias(&token_preset)
            == agent_evolution_config::subscription::canonical_alias(&wanted.to_ascii_lowercase())
    }

    /// Remove this line's writable file and the legacy file only when the
    /// legacy file records the same line. A legacy file belonging to another
    /// line is someone else's credential and is left alone.
    fn remove_tokens(&self) -> std::result::Result<usize, String> {
        let _guard = self.lock_token()?;
        let mut removed = 0;
        match fs::remove_file(&self.token_file) {
            Ok(()) => removed += 1,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(format!("remove {}: {err}", self.token_file.display())),
        }
        if let Some(legacy) = &self.legacy_file {
            match self.read_token_file(legacy) {
                Ok(Some(token)) if self.token_matches_preset(&token) => {
                    match fs::remove_file(legacy) {
                        Ok(()) => removed += 1,
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                        Err(err) => return Err(format!("remove {}: {err}", legacy.display())),
                    }
                }
                // A foreign or unreadable legacy file is not this line's to
                // delete. The operator can still remove it explicitly.
                Ok(_) | Err(_) => {}
            }
        }
        Ok(removed)
    }

    /// Take an OS file lock shared by every process using this token file.
    /// `std::fs::File::lock` is advisory and released when the handle drops,
    /// including when the process dies, so a crashed refresh cannot wedge the
    /// next one.
    fn lock_token(&self) -> std::result::Result<File, String> {
        if let Some(parent) = self.token_file.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("create {}: {err}", parent.display()))?;
        }
        let lock_path = self.token_file.with_extension("lock");
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)
            .map_err(|err| format!("open {}: {err}", lock_path.display()))?;
        let _ = restrict_permissions(&lock_path);
        file.lock()
            .map_err(|err| format!("lock {}: {err}", lock_path.display()))?;
        Ok(file)
    }

    fn save_token(&self, token: &StoredToken) -> std::result::Result<(), String> {
        let _guard = self.lock_token()?;
        self.write_token(token)
    }

    fn write_token(&self, token: &StoredToken) -> std::result::Result<(), String> {
        let text =
            serde_json::to_vec_pretty(token).map_err(|err| format!("encode token: {err}"))?;
        let payload = protect(&text, &self.token_file)?;
        let temp = self.token_file.with_extension(format!(
            "json.{}.{}.tmp",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // The file is private from its first byte, not only after chmod.
            options.mode(0o600);
        }
        let mut file = options
            .open(&temp)
            .map_err(|err| format!("create {}: {err}", temp.display()))?;
        // `create_new` refuses a pre-existing symlink, so the write cannot be
        // redirected outside the token directory by a planted temp file.
        restrict_permissions(&temp)?;
        if let Err(err) = file.write_all(&payload).and_then(|()| file.sync_all()) {
            let _ = fs::remove_file(&temp);
            return Err(format!("write {}: {err}", temp.display()));
        }
        drop(file);
        if let Err(err) = fs::rename(&temp, &self.token_file) {
            let _ = fs::remove_file(&temp);
            return Err(format!("rename {}: {err}", self.token_file.display()));
        }
        Ok(())
    }

    fn refresh(
        &self,
        refresh_token: &str,
        old: &StoredToken,
    ) -> std::result::Result<StoredToken, String> {
        if self.preset() == "workbuddy" {
            return self.refresh_workbuddy(old);
        }
        if self.preset() == "openrouter" {
            return Err(
                "OpenRouter OAuth returns a permanent API key; there is nothing to refresh"
                    .to_string(),
            );
        }
        if self.preset() == "github-copilot" {
            return self.exchange_copilot_token(refresh_token, old);
        }
        if self.config.token_style() == "json" {
            let mut body = json!({
                "grant_type": "refresh_token",
                "refresh_token": refresh_token,
                "client_id": self.client_id(old),
            });
            if !self.config.client_secret.trim().is_empty() {
                body["client_secret"] = json!(self.config.client_secret.trim());
            }
            return self.exchange_json(body, refresh_token, old);
        }
        let mut fields = vec![
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("client_id", self.client_id(old)),
        ];
        if !self.config.client_secret.trim().is_empty() {
            fields.push(("client_secret", self.config.client_secret.trim()));
        }
        if !self.config.scope.trim().is_empty() {
            fields.push(("scope", self.config.scope.trim()));
        }
        if !self.config.audience.trim().is_empty() {
            fields.push(("audience", self.config.audience.trim()));
        }
        self.exchange_form(&fields, refresh_token, old)
    }

    fn client_id<'a>(&'a self, old: &'a StoredToken) -> &'a str {
        if old.client_id.trim().is_empty() {
            self.config.client_id.trim()
        } else {
            old.client_id.trim()
        }
    }

    fn http_client(&self) -> std::result::Result<agent_evolution_net::Client, String> {
        agent_evolution_net::Client::new(agent_evolution_net::ClientOptions {
            timeout: TOKEN_TIMEOUT,
            ca_file: self.ca_file.clone(),
            ..agent_evolution_net::ClientOptions::default()
        })
        .map_err(|err| err.to_string())
    }

    fn get_with_headers(
        &self,
        url: &str,
        headers: &[(String, String)],
    ) -> std::result::Result<agent_evolution_net::Response, String> {
        self.http_client()?
            .get_with_headers(url, headers)
            .map_err(|err| err.to_string())
    }

    fn post_json_with_headers(
        &self,
        url: &str,
        body: &[u8],
        headers: &[(String, String)],
    ) -> std::result::Result<agent_evolution_net::Response, String> {
        self.http_client()?
            .post_with_headers(url, "application/json", headers, body)
            .map_err(|err| err.to_string())
    }

    /// Refresh a WorkBuddy browser-authorized token. Its endpoint returns a
    /// whole new `auth` block, not an RFC 6749 token response.
    fn refresh_workbuddy(&self, old: &StoredToken) -> std::result::Result<StoredToken, String> {
        if old.refresh_token.trim().is_empty() {
            return Err(
                "workbuddy refresh token is empty; run `agent-evolution auth login`".to_string(),
            );
        }
        let (backend, domain) = workbuddy_backend_and_domain(old);
        let url = format!("{backend}/v2/plugin/auth/token/refresh");
        let mut headers = workbuddy_headers(old, &domain, &backend);
        headers.push((
            "x-refresh-token".to_string(),
            old.refresh_token.trim().to_string(),
        ));
        headers.push((
            "x-auth-refresh-source".to_string(),
            workbuddy_refresh_source(&domain).to_string(),
        ));
        let response = self
            .post_json_with_headers(&url, b"{}", &headers)
            .map_err(|err| format!("workbuddy refresh: {err}"))?;
        let text = response.text();
        if !response.is_success() {
            return Err(format!(
                "workbuddy refresh HTTP {}: {}",
                response.status,
                clip(&text)
            ));
        }
        parse_workbuddy_credential(&text, &backend, &domain).map(|mut token| {
            // The refresh surface returns only a token block; keep the
            // identity and the previous refresh token when it omits them.
            if token.refresh_token.is_empty() {
                token.refresh_token = old.refresh_token.clone();
            }
            if token.account_id.is_empty() {
                token.account_id = old.account_id.clone();
            }
            if token.expires_at == 0 {
                token.expires_at = old.expires_at;
            }
            token
        })
    }

    /// Read the signed-in WorkBuddy account. A failure is not fatal: the token
    /// itself is usable, and the identity only labels the stored account.
    fn workbuddy_account(&self, token: &StoredToken) -> Option<(String, String)> {
        let (backend, domain) = workbuddy_backend_and_domain(token);
        let headers = workbuddy_headers(token, &domain, &backend);
        let response = self
            .get_with_headers(&format!("{backend}/v2/plugin/account"), &headers)
            .ok()?;
        if !response.is_success() {
            return None;
        }
        let root: serde_json::Value = serde_json::from_str(&response.text()).ok()?;
        let data = root.get("data")?.as_object()?;
        let account = data
            .get("account")
            .and_then(|v| v.as_object())
            .unwrap_or(data);
        let uid = account
            .get("uid")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let nickname = account
            .get("nickname")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        Some((uid, nickname))
    }

    fn exchange_form(
        &self,
        fields: &[(&str, &str)],
        old_refresh: &str,
        old: &StoredToken,
    ) -> std::result::Result<StoredToken, String> {
        let body = form_encode(fields);
        let response = self
            .post_form_raw(self.config.token_url.trim(), &body)
            .map_err(|err| format!("token endpoint: {err}"))?;
        self.token_from_json(&response.text(), old_refresh, old)
    }

    fn exchange_json(
        &self,
        body: serde_json::Value,
        old_refresh: &str,
        old: &StoredToken,
    ) -> std::result::Result<StoredToken, String> {
        let bytes = serde_json::to_vec(&body).map_err(|err| format!("encode token body: {err}"))?;
        let response = self
            .post_json_raw(self.config.token_url.trim(), &bytes)
            .map_err(|err| format!("token endpoint: {err}"))?;
        self.token_from_json(&response.text(), old_refresh, old)
    }

    fn post_form(
        &self,
        url: &str,
        body: &str,
    ) -> std::result::Result<agent_evolution_net::Response, String> {
        let response = self.post_form_raw(url, body)?;
        if !response.is_success() {
            return Err(format!(
                "HTTP {}: {}",
                response.status,
                clip(&response.text())
            ));
        }
        Ok(response)
    }

    /// Like [`Runtime::post_form`] but a non-2xx body is returned to the caller.
    /// Device polling uses this: `authorization_pending` arrives as HTTP 400 and
    /// is a state, not a failure.
    fn post_form_raw(
        &self,
        url: &str,
        body: &str,
    ) -> std::result::Result<agent_evolution_net::Response, String> {
        self.post_raw(url, "application/x-www-form-urlencoded", body.as_bytes())
    }

    fn post_json_raw(
        &self,
        url: &str,
        body: &[u8],
    ) -> std::result::Result<agent_evolution_net::Response, String> {
        self.post_raw(url, "application/json", body)
    }

    fn post_raw(
        &self,
        url: &str,
        content_type: &str,
        body: &[u8],
    ) -> std::result::Result<agent_evolution_net::Response, String> {
        let client = agent_evolution_net::Client::new(agent_evolution_net::ClientOptions {
            timeout: TOKEN_TIMEOUT,
            ca_file: self.ca_file.clone(),
            ..agent_evolution_net::ClientOptions::default()
        })
        .map_err(|err| err.to_string())?;
        client
            .post_with_headers(
                url,
                content_type,
                &[("Accept".to_string(), "application/json".to_string())],
                body,
            )
            .map_err(|err| err.to_string())
    }

    fn device_start(&self) -> std::result::Result<DeviceStart, String> {
        let mut fields = vec![("client_id", self.config.client_id.trim())];
        if !self.config.scope.trim().is_empty() {
            fields.push(("scope", self.config.scope.trim()));
        }
        if !self.config.audience.trim().is_empty() {
            fields.push(("audience", self.config.audience.trim()));
        }
        if self.preset() == "xai" {
            // DSH's xAI client identifies itself this way; the device endpoint
            // accepts the extra parameter as an attribution hint.
            fields.push(("referrer", "pi"));
        }
        let pkce_verifier = if self.preset().starts_with("minimax-code") {
            // MiniMax Code's public device client requires PKCE: the challenge
            // rides on the device request, the verifier on every token poll.
            random_token(32)?
        } else {
            String::new()
        };
        let pkce_challenge = if pkce_verifier.is_empty() {
            String::new()
        } else {
            base64url(&agent_evolution_core::sha256_bytes(
                pkce_verifier.as_bytes(),
            ))
        };
        if !pkce_challenge.is_empty() {
            fields.push(("code_challenge", pkce_challenge.as_str()));
            fields.push(("code_challenge_method", "S256"));
        }
        let body = form_encode(&fields);
        let response = self
            .post_form(self.config.device_authorization_url.trim(), &body)
            .map_err(|err| format!("device authorization: {err}"))?;
        let mut start: DeviceStart = serde_json::from_str(&response.text()).map_err(|_| {
            format!(
                "device authorization returned non-JSON: {}",
                clip(&response.text())
            )
        })?;
        start.pkce_verifier = pkce_verifier;
        Ok(start)
    }

    fn poll_device(&self, start: &DeviceStart) -> std::result::Result<StoredToken, String> {
        let expires = if start.expires_in > 0 {
            start.expires_in
        } else {
            600
        };
        let deadline = Instant::now() + Duration::from_secs(expires as u64);
        let mut interval = start.interval.max(1) as u64;
        loop {
            if Instant::now() >= deadline {
                return Err("device authorization expired before it was approved".to_string());
            }
            std::thread::sleep(Duration::from_secs(interval));
            let mut fields = vec![
                ("grant_type", DEVICE_GRANT),
                ("device_code", start.device_code.as_str()),
                ("client_id", self.config.client_id.trim()),
            ];
            if !start.pkce_verifier.is_empty() {
                fields.push(("code_verifier", start.pkce_verifier.as_str()));
            }
            let body = form_encode(&fields);
            let response = self
                .post_form_raw(self.config.token_url.trim(), &body)
                .map_err(|err| format!("device token poll: {err}"))?;
            let text = response.text();
            let parsed: TokenResponse = serde_json::from_str(&text).unwrap_or_default();
            match parsed.error.as_deref() {
                Some("authorization_pending") => continue,
                Some("slow_down") => {
                    interval = interval.saturating_add(5);
                    continue;
                }
                Some("access_denied") => {
                    return Err("authorization was denied".to_string());
                }
                Some("expired_token") => {
                    return Err("device code expired".to_string());
                }
                Some(error) if !error.is_empty() => {
                    let detail = parsed.error_description.unwrap_or_default();
                    return Err(if detail.is_empty() {
                        error.to_string()
                    } else {
                        format!("{error}: {detail}")
                    });
                }
                _ => {}
            }
            if !response.is_success() {
                return Err(format!(
                    "token endpoint HTTP {}: {}",
                    response.status,
                    clip(&text)
                ));
            }
            return self.token_from_json(&text, "", &StoredToken::default());
        }
    }

    /// Exchange a GitHub access token for a short-lived Copilot token.
    ///
    /// The GitHub token stays in `refresh_token`: it is the long-lived
    /// credential, and a Copilot refresh is just this exchange again.
    fn exchange_copilot_token(
        &self,
        github_token: &str,
        old: &StoredToken,
    ) -> std::result::Result<StoredToken, String> {
        let url = self.config.copilot_token_url.trim();
        if url.is_empty() {
            return Err("oauth.copilotTokenUrl is empty".to_string());
        }
        let client = agent_evolution_net::Client::new(agent_evolution_net::ClientOptions {
            timeout: TOKEN_TIMEOUT,
            ca_file: self.ca_file.clone(),
            ..agent_evolution_net::ClientOptions::default()
        })
        .map_err(|err| err.to_string())?;
        let response = client
            .get_with_headers(url, &self.copilot_token_headers(github_token))
            .map_err(|err| format!("copilot token endpoint: {err}"))?;
        if !response.is_success() {
            return Err(format!(
                "copilot token endpoint HTTP {}: {}",
                response.status,
                clip(&response.text())
            ));
        }
        let text = response.text();
        let parsed: CopilotTokenResponse = serde_json::from_str(&text)
            .map_err(|_| format!("copilot token endpoint returned non-JSON: {}", clip(&text)))?;
        if parsed.token.trim().is_empty() {
            return Err("copilot token endpoint returned no token".to_string());
        }
        let expires_at = if parsed.expires_at > 0 {
            parsed.expires_at.saturating_sub(REFRESH_SKEW_SECS)
        } else {
            0
        };
        Ok(StoredToken {
            access_token: parsed.token,
            refresh_token: github_token.to_string(),
            expires_at,
            token_type: "Bearer".to_string(),
            scope: self.config.scope.clone(),
            preset: self.preset(),
            account_id: old.account_id.clone(),
            client_id: self.client_id(old).to_string(),
            base_url: copilot_base_from_token(&parsed.proxy_ep),
            domain: String::new(),
            backend: String::new(),
        })
    }

    fn copilot_token_headers(&self, github_token: &str) -> Vec<(String, String)> {
        vec![
            ("Accept".to_string(), "application/json".to_string()),
            (
                "Authorization".to_string(),
                format!("Bearer {github_token}"),
            ),
            ("User-Agent".to_string(), COPILOT_UA.to_string()),
            ("Editor-Version".to_string(), COPILOT_EDITOR.to_string()),
            (
                "Editor-Plugin-Version".to_string(),
                COPILOT_PLUGIN.to_string(),
            ),
            (
                "Copilot-Integration-Id".to_string(),
                "vscode-chat".to_string(),
            ),
        ]
    }

    fn token_from_json(
        &self,
        text: &str,
        old_refresh: &str,
        old: &StoredToken,
    ) -> std::result::Result<StoredToken, String> {
        let parsed: TokenResponse = serde_json::from_str(text)
            .map_err(|_| format!("token endpoint returned non-JSON: {}", clip(text)))?;
        if let Some(error) = parsed.error.as_deref().filter(|e| !e.is_empty()) {
            let detail = parsed.error_description.unwrap_or_default();
            return Err(if detail.is_empty() {
                error.to_string()
            } else {
                format!("{error}: {detail}")
            });
        }
        let access_token = parsed
            .access_token
            .filter(|t| !t.is_empty())
            .ok_or_else(|| "token endpoint returned no access_token".to_string())?;
        let expires_at = match parsed.expires_in {
            Some(seconds) if seconds > 0 => {
                unix_now().saturating_add(seconds.saturating_sub(REFRESH_SKEW_SECS))
            }
            _ => 0,
        };
        let account_id = parsed
            .account_id
            .filter(|id| !id.is_empty())
            .or_else(|| jwt_chatgpt_account(&access_token))
            .or_else(|| parsed.id_token.as_deref().and_then(jwt_chatgpt_account))
            .unwrap_or_else(|| old.account_id.clone());
        Ok(StoredToken {
            access_token,
            refresh_token: parsed
                .refresh_token
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| old_refresh.to_string()),
            expires_at,
            token_type: parsed.token_type.unwrap_or_else(|| "Bearer".to_string()),
            scope: parsed.scope.unwrap_or_else(|| self.config.scope.clone()),
            preset: self.preset(),
            account_id,
            client_id: self.client_id(old).to_string(),
            base_url: old.base_url.clone(),
            domain: String::new(),
            backend: String::new(),
        })
    }

    /// Start a ZCode CLI authorization flow. `provider` selects the deployment
    /// (`bigmodel` for the CN site, `zai` for the international one).
    fn glm_init(&self, base: &str, region: &str) -> std::result::Result<GlmFlow, String> {
        let provider = if region == "intl" { "zai" } else { "bigmodel" };
        let poll_token = random_hex(32)?;
        let body = serde_json::to_vec(&json!({ "provider": provider }))
            .map_err(|err| format!("encode GLM init: {err}"))?;
        let url = format!("{}/oauth/cli/init", base.trim_end_matches('/'));
        let response = self
            .post_json_with_headers(&url, &body, &glm_headers(&poll_token))
            .map_err(|err| format!("GLM init: {err}"))?;
        let text = response.text();
        if !response.is_success() {
            return Err(format!(
                "GLM init HTTP {}: {}",
                response.status,
                clip(&text)
            ));
        }
        let root: serde_json::Value = serde_json::from_str(&text)
            .map_err(|_| format!("GLM init returned non-JSON: {}", clip(&text)))?;
        let data = glm_body(&root)
            .ok_or_else(|| format!("GLM init response has no flow fields: {}", clip(&text)))?;
        let mut flow = GlmFlow {
            flow_id: string_field(data, &["flow_id", "flowId"]).to_string(),
            authorize_url: string_field(data, &["authorize_url", "authorizeUrl"]).to_string(),
            expires_at: data.get("expires_at").and_then(|v| v.as_i64()).unwrap_or(0),
            poll_interval_sec: data
                .get("poll_interval_sec")
                .and_then(|v| v.as_i64())
                .unwrap_or(0),
            poll_token,
        };
        if flow.flow_id.is_empty() || flow.authorize_url.is_empty() {
            return Err(format!(
                "GLM init response is missing flow_id or authorize_url: {}",
                clip(&text)
            ));
        }
        if flow.expires_at <= 0 {
            return Err("GLM init response has no positive expires_at".to_string());
        }
        if flow.poll_interval_sec <= 0 {
            flow.poll_interval_sec = 1;
        }
        Ok(flow)
    }

    /// Poll one ZCode flow. `None` means the browser has not approved it yet;
    /// `Some` carries the provider token block.
    fn glm_poll(
        &self,
        base: &str,
        flow: &GlmFlow,
        region: &str,
    ) -> std::result::Result<Option<GlmAuth>, String> {
        let url = format!(
            "{}/oauth/cli/poll/{}",
            base.trim_end_matches('/'),
            flow.flow_id
        );
        let response = self
            .get_with_headers(&url, &glm_headers(&flow.poll_token))
            .map_err(|err| format!("GLM poll: {err}"))?;
        let text = response.text();
        if response.status >= 500 || response.status == 408 || response.status == 429 {
            return Ok(None);
        }
        if !response.is_success() {
            return Err(format!(
                "GLM poll HTTP {}: {}",
                response.status,
                clip(&text)
            ));
        }
        let root: serde_json::Value = serde_json::from_str(&text)
            .map_err(|_| format!("GLM poll returned non-JSON: {}", clip(&text)))?;
        if let Some(code) = root.get("code") {
            let success = match code {
                serde_json::Value::Number(n) => n.as_i64() == Some(0),
                serde_json::Value::String(s) => s.trim() == "0",
                _ => false,
            };
            if !success {
                let message = string_field(&root, &["msg", "message"]);
                return Err(format!("GLM poll rejected with code {} {}", code, message));
            }
        }
        let data = glm_body(&root)
            .ok_or_else(|| format!("GLM poll response has no body: {}", clip(&text)))?;
        match string_field(data, &["status"]) {
            "pending" => Ok(None),
            "ready" => {
                let key = if region == "intl" { "zai" } else { "bigmodel" };
                let provider = data
                    .get(key)
                    .ok_or_else(|| format!("GLM poll is ready but has no {key} block"))?;
                let access_token = string_field(provider, &["access_token", "accessToken"]);
                if access_token.is_empty() {
                    return Ok(None);
                }
                let user = data.get("user").unwrap_or(&serde_json::Value::Null);
                Ok(Some(GlmAuth {
                    access_token: access_token.to_string(),
                    user_id: string_field(user, &["user_id", "userId"]).to_string(),
                    email: string_field(user, &["email"]).to_string(),
                    name: string_field(user, &["name"]).to_string(),
                }))
            }
            other => Err(format!("GLM poll returned unknown status {other:?}")),
        }
    }

    /// Exchange a ZCode OAuth access token for a Coding Plan key
    /// (`{apiKeyId}.{secretKey}`). The CN business plane accepts the raw access
    /// token; the international one first exchanges it for a business JWT.
    fn glm_exchange(
        &self,
        business: &str,
        region: &str,
        oauth_access: &str,
    ) -> std::result::Result<String, String> {
        let authorization = if region == "intl" {
            let url = format!("{}/api/auth/z/login", business.trim_end_matches('/'));
            let body = serde_json::to_vec(&json!({ "token": oauth_access }))
                .map_err(|err| format!("encode GLM business login: {err}"))?;
            let response = self
                .post_json_with_headers(&url, &body, &glm_headers(""))
                .map_err(|err| format!("GLM business login: {err}"))?;
            let text = response.text();
            if !response.is_success() {
                return Err(format!(
                    "GLM business login HTTP {}: {}",
                    response.status,
                    clip(&text)
                ));
            }
            let root: serde_json::Value = serde_json::from_str(&text)
                .map_err(|_| format!("GLM business login returned non-JSON: {}", clip(&text)))?;
            let data = glm_body(&root).unwrap_or(&root);
            let token = string_field(data, &["access_token", "accessToken"]);
            if token.is_empty() {
                return Err(format!(
                    "GLM business login returned no access_token: {}",
                    clip(&text)
                ));
            }
            format!("Bearer {token}")
        } else {
            oauth_access.to_string()
        };

        let customer_url = format!(
            "{}/api/biz/customer/getCustomerInfo",
            business.trim_end_matches('/')
        );
        let customer = self.glm_get_json(&customer_url, &authorization)?;
        let data = glm_body(&customer).unwrap_or(&customer);
        let orgs = data
            .get("organizations")
            .or_else(|| data.get("orgs"))
            .and_then(|v| v.as_array())
            .ok_or_else(|| "GLM customer info has no organizations list".to_string())?;
        if orgs.is_empty() {
            return Err("GLM account has no organization".to_string());
        }
        let org = orgs
            .iter()
            .find(|v| glm_display_name(v).contains("默认机构"))
            .unwrap_or(&orgs[0]);
        let org_id = string_field(org, &["organizationId", "id", "orgId"]);
        if org_id.is_empty() {
            return Err("GLM customer info has no organization id".to_string());
        }
        let projects = org
            .get("projects")
            .and_then(|v| v.as_array())
            .ok_or_else(|| "GLM organization has no projects list".to_string())?;
        if projects.is_empty() {
            return Err("GLM organization has no project".to_string());
        }
        let project = projects
            .iter()
            .find(|v| glm_display_name(v).contains("默认项目"))
            .unwrap_or(&projects[0]);
        let project_id = string_field(project, &["projectId", "id"]);
        if project_id.is_empty() {
            return Err("GLM customer info has no project id".to_string());
        }
        let keys_url = format!(
            "{}/api/biz/v1/organization/{}/projects/{}/api_keys",
            business.trim_end_matches('/'),
            url_encode(org_id),
            url_encode(project_id)
        );
        let mut api_key_id = String::new();
        if let Ok(listed) = self.glm_get_json(&keys_url, &authorization) {
            let listed = glm_body(&listed).unwrap_or(&listed);
            let items = if let Some(items) = listed.as_array() {
                Some(items.as_slice())
            } else {
                listed
                    .get("apiKeys")
                    .or_else(|| listed.get("list"))
                    .and_then(|v| v.as_array())
                    .map(Vec::as_slice)
            };
            if let Some(items) = items {
                for item in items {
                    if string_field(item, &["name"]) == GLM_KEY_NAME {
                        api_key_id = string_field(item, &["apiKey", "apiKeyId", "id"]).to_string();
                        if !api_key_id.is_empty() {
                            break;
                        }
                    }
                }
            }
        }
        if api_key_id.is_empty() {
            let body = serde_json::to_vec(&json!({ "name": GLM_KEY_NAME }))
                .map_err(|err| format!("encode GLM key create: {err}"))?;
            let response = self
                .post_json_with_headers(&keys_url, &body, &glm_auth_headers(&authorization))
                .map_err(|err| format!("GLM key create: {err}"))?;
            let text = response.text();
            if !response.is_success() {
                return Err(format!(
                    "GLM key create HTTP {}: {}",
                    response.status,
                    clip(&text)
                ));
            }
            let root: serde_json::Value = serde_json::from_str(&text)
                .map_err(|_| format!("GLM key create returned non-JSON: {}", clip(&text)))?;
            let data = glm_body(&root).unwrap_or(&root);
            api_key_id = string_field(data, &["apiKey", "apiKeyId", "id"]).to_string();
            if api_key_id.is_empty() {
                return Err(format!(
                    "GLM key create returned no apiKey: {}",
                    clip(&text)
                ));
            }
        }
        let copy_url = format!(
            "{}/api/biz/v1/organization/{}/projects/{}/api_keys/copy/{}",
            business.trim_end_matches('/'),
            url_encode(org_id),
            url_encode(project_id),
            url_encode(&api_key_id)
        );
        let copied = self.glm_get_json(&copy_url, &authorization)?;
        let copied = glm_body(&copied).unwrap_or(&copied);
        let secret = string_field(copied, &["secretKey", "secret_key"]);
        if secret.is_empty() {
            return Err("GLM key copy returned no secretKey".to_string());
        }
        Ok(format!("{api_key_id}.{secret}"))
    }

    fn glm_get_json(
        &self,
        url: &str,
        authorization: &str,
    ) -> std::result::Result<serde_json::Value, String> {
        let mut headers = glm_auth_headers(authorization);
        headers.push(("Accept".to_string(), "application/json".to_string()));
        let response = self
            .get_with_headers(url, &headers)
            .map_err(|err| format!("GLM GET {url}: {err}"))?;
        let text = response.text();
        if !response.is_success() {
            return Err(format!(
                "GLM GET {url} HTTP {}: {}",
                response.status,
                clip(&text)
            ));
        }
        let root: serde_json::Value = serde_json::from_str(&text)
            .map_err(|_| format!("GLM GET {url} returned non-JSON: {}", clip(&text)))?;
        if let Some(error) = glm_business_error(&root) {
            return Err(format!("GLM GET {url} rejected: {error}"));
        }
        Ok(root)
    }
}

/// A per-request token provider for `agent_evolution_llm::Options`.
pub fn token_source(
    cfg: &Config,
) -> Option<Arc<dyn Fn() -> std::result::Result<String, String> + Send + Sync>> {
    let runtime = Runtime::from_config(cfg)?;
    Some(Arc::new(move || runtime.access_token()))
}

/// A per-request base URL provider for providers whose token names its host.
/// GitHub Copilot carries an account-specific API host and WorkBuddy carries
/// its deployment; every other preset has a stable `baseUrl` and gets `None`.
pub fn base_url_source(
    cfg: &Config,
) -> Option<Arc<dyn Fn() -> std::result::Result<String, String> + Send + Sync>> {
    let runtime = Runtime::from_config(cfg)?;
    if !matches!(runtime.preset().as_str(), "github-copilot" | "workbuddy") {
        return None;
    }
    Some(Arc::new(move || runtime.base_url()))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct GlmFlow {
    flow_id: String,
    authorize_url: String,
    expires_at: i64,
    poll_interval_sec: i64,
    /// The bearer value this client sent at init. The poll endpoint requires the
    /// same value; it is not returned by the server.
    #[serde(skip)]
    poll_token: String,
}

#[derive(Debug, Default)]
struct GlmAuth {
    access_token: String,
    user_id: String,
    email: String,
    name: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct DeviceStart {
    device_code: String,
    user_code: String,
    verification_uri: String,
    verification_uri_complete: String,
    interval: i64,
    expires_in: i64,
    /// PKCE verifier this client generated before the device request. It is not
    /// part of the server's response, so it is skipped when deserialising.
    #[serde(skip)]
    pkce_verifier: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "snake_case")]
struct TokenResponse {
    access_token: Option<String>,
    refresh_token: Option<String>,
    id_token: Option<String>,
    account_id: Option<String>,
    expires_in: Option<i64>,
    token_type: Option<String>,
    scope: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

/// GitHub Copilot's second-stage token response. It is deliberately not the
/// generic [`TokenResponse`]: the access token is named `token`, and expiry is
/// an absolute Unix second rather than a duration.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct CopilotTokenResponse {
    token: String,
    expires_at: i64,
    #[serde(rename = "proxy-ep")]
    proxy_ep: String,
}

fn copilot_base_from_token(proxy_ep: &str) -> String {
    let value = proxy_ep.trim().trim_end_matches('/');
    if value.is_empty() {
        return COPILOT_FALLBACK_BASE.to_string();
    }
    if let Some(rest) = value.strip_prefix("proxy.") {
        return format!("https://api.{rest}");
    }
    if value.starts_with("https://") || value.starts_with("http://") {
        return value.to_string();
    }
    format!("https://api.{value}")
}

/// `agent-evolution auth <login|status|logout>`.
pub fn run(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    let Some(command) = args.first().map(String::as_str) else {
        let _ = stderr.write_all(
            b"agent-evolution auth: want login, status or logout\n\
              usage: agent-evolution auth login [--device|--code] [--no-browser] [--manual-code] [--account <name>]\n\
              \x20      agent-evolution auth status [--account <name>]\n\
              \x20      agent-evolution auth logout [--account <name>]\n\
              For API-key lines set AGENT_EVOLUTION_API_KEY before login (run `agent-evolution auth status` to see the line).\n",
        );
        return EXIT_USAGE;
    };
    let mut cfg = match load_config() {
        Ok(cfg) => cfg,
        Err(message) => {
            let _ = writeln!(stderr, "agent-evolution auth: {message}");
            return EXIT_FAILURE;
        }
    };
    if matches!(command, "login" | "status" | "logout") {
        match requested_account(&args[1..]) {
            Ok(Some(account)) => {
                cfg.oauth.account = account;
                if let Err(err) = cfg.validate() {
                    let _ = writeln!(stderr, "agent-evolution auth: {err}");
                    return EXIT_FAILURE;
                }
            }
            Ok(None) => {}
            Err(message) => {
                let _ = writeln!(stderr, "agent-evolution auth: {message}");
                return EXIT_USAGE;
            }
        }
    }
    let Some(runtime) = Runtime::from_config(&cfg) else {
        let _ = writeln!(
            stderr,
            "agent-evolution auth: oauth is not configured; set oauth.preset to a built-in subscription id or fill oauth.clientId/oauth.tokenUrl/oauth.authorizeUrl in config.json"
        );
        return EXIT_FAILURE;
    };
    match command {
        "login" => login(&runtime, &args[1..], stdout, stderr),
        "status" => status(&runtime, stdout, stderr),
        "logout" => logout(&runtime, stdout, stderr),
        "-h" | "--help" | "help" => {
            let _ = stdout.write_all(
                b"usage: agent-evolution auth login [--device|--code] [--no-browser] [--manual-code] [--account <name>]\n\
                  \x20      agent-evolution auth status [--account <name>]\n\
                  \x20      agent-evolution auth logout [--account <name>]\n",
            );
            EXIT_OK
        }
        other => {
            let _ = writeln!(stderr, "agent-evolution auth: unknown command {other:?}");
            EXIT_USAGE
        }
    }
}

/// Pull `--account <name>` out of a command tail. Empty is the default account;
/// an empty flag value is a usage error rather than a silent default.
fn requested_account(args: &[String]) -> std::result::Result<Option<String>, String> {
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--account" {
            let value = args
                .get(index + 1)
                .ok_or_else(|| "--account needs a name".to_string())?;
            let value = value.trim();
            if value.is_empty() {
                return Err("--account needs a non-empty name".to_string());
            }
            return Ok(Some(value.to_string()));
        }
        index += 1;
    }
    Ok(None)
}

fn load_config() -> std::result::Result<Config, String> {
    let path = agent_evolution_config::default_path().map_err(|err| err.to_string())?;
    let cfg = Config::load(&path).map_err(|err| err.to_string())?;
    cfg.validate().map_err(|err| err.to_string())?;
    Ok(cfg)
}

fn login(
    runtime: &Runtime,
    args: &[String],
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32 {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        let _ = stdout.write_all(
            b"usage: agent-evolution auth login [--device|--code] [--no-browser] [--manual-code]\n\
              \n\
              --device       use RFC 8628 device authorization\n\
              --code         use loopback authorization code + PKCE\n\
              --no-browser   print the URL instead of opening a browser\n\
              --manual-code  paste the provider's code#state instead of binding a loopback port\n\
              \n\
              For API-key lines set AGENT_EVOLUTION_API_KEY before login.\n\
              WorkBuddy uses its own browser state/poll flow; the flags above do not apply.\n",
        );
        return EXIT_OK;
    }
    let force_device = args.iter().any(|a| a == "--device");
    let force_code = args.iter().any(|a| a == "--code");
    let manual_code = args.iter().any(|a| a == "--manual-code");
    let glm_login = runtime.line().is_some_and(|line| {
        line.id.starts_with("glm-coding-plan")
            && line.auth == agent_evolution_config::subscription::AuthKind::OAuth
    });
    if (runtime.preset() == "workbuddy" || glm_login) && (force_device || force_code || manual_code)
    {
        let _ = writeln!(
            stderr,
            "agent-evolution auth: this subscription uses its own browser flow; --device, --code and --manual-code do not apply"
        );
        return EXIT_USAGE;
    }
    if runtime
        .line()
        .is_some_and(agent_evolution_config::subscription::SubscriptionLine::is_api_key)
    {
        return match login_api_key(runtime, stdout) {
            Ok(token) => save_login(runtime, token, stdout, stderr),
            Err(message) => {
                let _ = writeln!(stderr, "agent-evolution auth: {message}");
                EXIT_FAILURE
            }
        };
    }
    if force_device && force_code {
        let _ = writeln!(
            stderr,
            "agent-evolution auth: choose --device or --code, not both"
        );
        return EXIT_USAGE;
    }
    if manual_code && force_device {
        let _ = writeln!(
            stderr,
            "agent-evolution auth: --manual-code is an authorization-code flow; it cannot be combined with --device"
        );
        return EXIT_USAGE;
    }
    let open = !args.iter().any(|a| a == "--no-browser");
    if runtime.preset() == "github-copilot" && (force_code || manual_code) {
        let _ = writeln!(
            stderr,
            "agent-evolution auth: github-copilot uses GitHub device authorization; use --device"
        );
        return EXIT_USAGE;
    }
    match login_flow(runtime, force_device, force_code, manual_code, open, stdout) {
        Ok(token) => save_login(runtime, token, stdout, stderr),
        Err(message) => {
            let _ = writeln!(stderr, "agent-evolution auth: {message}");
            EXIT_FAILURE
        }
    }
}

/// Run the interactive half of `agent-evolution auth login` for a web-created runtime.
/// The caller watches the lines this writes for `open:` and `code:`; the token
/// is returned but not stored, so a failed config write can be reported before
/// the old token is replaced.
pub fn login_oauth(
    cfg: &Config,
    stdout: &mut dyn Write,
) -> std::result::Result<StoredToken, String> {
    let runtime = Runtime::from_config(cfg)
        .ok_or_else(|| "oauth is not configured for this line".to_string())?;
    if runtime
        .line()
        .is_some_and(agent_evolution_config::subscription::SubscriptionLine::is_api_key)
    {
        return Err("this line takes an API key, not a browser login".to_string());
    }
    login_flow(&runtime, false, false, false, false, stdout)
}

/// Store a token returned by [`login_oauth`]. The target config must already
/// name the preset whose token file should be written.
pub fn save_token_for(cfg: &Config, token: &StoredToken) -> std::result::Result<(), String> {
    let runtime = Runtime::from_config(cfg)
        .ok_or_else(|| "oauth is not configured for this line".to_string())?;
    runtime.save_token(token)
}

/// Store an API key as the active token for one API-key line. The key lives in
/// the same protected token file as a browser token; it is never written to
/// `config.json`, returned by a route, or included in an error.
pub fn save_api_key(cfg: &Config, provider: &str, key: &str) -> std::result::Result<(), String> {
    let line = agent_evolution_config::subscription::find(provider)
        .ok_or_else(|| format!("{provider} is not a built-in subscription line"))?;
    if !line.is_api_key() {
        return Err(format!("{} is not an API-key line", line.id));
    }
    let runtime = Runtime::from_config(cfg)
        .ok_or_else(|| "oauth is not configured for this line".to_string())?;
    runtime.save_token(&StoredToken {
        access_token: key.to_string(),
        token_type: "Bearer".to_string(),
        preset: line.id.to_string(),
        base_url: line.base_url.to_string(),
        ..StoredToken::default()
    })
}

/// The preset recorded in the current token file, if it holds a token. This
/// never returns the token itself; it exists so a switch can refuse to send a
/// credential that belongs to a different line.
pub fn stored_preset(cfg: &Config) -> std::result::Result<Option<String>, String> {
    let Some(runtime) = Runtime::from_config(cfg) else {
        return Ok(None);
    };
    let token = runtime.load_token()?;
    if token.access_token.trim().is_empty() {
        return Ok(None);
    }
    let preset = token.preset.trim().to_string();
    if preset.is_empty() {
        return Ok(None);
    }
    Ok(Some(preset))
}

/// One stored account inside a built-in line. `id` is the suffix in
/// `<dataDir>/oauth/<line>.<id>.json`; empty is the historical default file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountCredential {
    pub id: String,
    pub label: String,
}

/// List accounts that have a readable, non-empty token for `line_id`.
///
/// This is discovery only: it never returns a token. A file whose recorded
/// preset belongs to another line is skipped, and an explicit `oauth.tokenFile`
/// disables account separation because all accounts would share that one file.
pub fn accounts_for_line(cfg: &Config, line_id: &str) -> Vec<AccountCredential> {
    if !cfg.oauth.token_file.trim().is_empty() {
        return Vec::new();
    }
    let Some(line) = agent_evolution_config::subscription::find(line_id) else {
        return Vec::new();
    };
    let dir = Path::new(&cfg.data_dir).join("oauth");
    let own_name = format!("{}.json", line.id);
    let prefix = format!("{}.", line.id);
    let mut ids = vec![String::new()];
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == own_name {
                continue;
            }
            let Some(rest) = name.strip_prefix(&prefix) else {
                continue;
            };
            let Some(account) = rest.strip_suffix(".json") else {
                continue;
            };
            if agent_evolution_config::valid_account_name(account) {
                ids.push(account.to_string());
            }
        }
    }
    ids.sort();
    ids.dedup();
    let mut out = Vec::new();
    for id in ids {
        let mut target = cfg.clone();
        target.provider = line.id.to_string();
        target.oauth.preset = line.id.to_string();
        target.oauth.account = id.clone();
        target.oauth.token_file.clear();
        let Some(runtime) = Runtime::from_config(&target) else {
            continue;
        };
        let Ok(token) = runtime.load_token() else {
            continue;
        };
        if token.access_token.trim().is_empty() || !runtime.token_matches_preset(&token) {
            continue;
        }
        let label = if id.is_empty() {
            let account = token.account_id.trim();
            if account.is_empty() {
                "默认".to_string()
            } else {
                account.to_string()
            }
        } else {
            id.clone()
        };
        out.push(AccountCredential { id, label });
    }
    out
}

fn login_flow(
    runtime: &Runtime,
    force_device: bool,
    force_code: bool,
    manual_code: bool,
    open: bool,
    stdout: &mut dyn Write,
) -> std::result::Result<StoredToken, String> {
    let glm_login = runtime.line().is_some_and(|line| {
        line.id.starts_with("glm-coding-plan")
            && line.auth == agent_evolution_config::subscription::AuthKind::OAuth
    });
    if runtime.preset() == "github-copilot" && (force_code || manual_code) {
        return Err("github-copilot uses GitHub device authorization; use --device".to_string());
    }
    let device =
        force_device || (!force_code && !runtime.config.device_authorization_url.trim().is_empty());
    if runtime.preset() == "openai-codex" && !force_code {
        login_codex_device(runtime, open, stdout)
    } else if runtime.preset() == "github-copilot" && !force_code {
        login_github_copilot(runtime, open, stdout)
    } else if runtime.preset() == "workbuddy" {
        login_workbuddy(runtime, open, stdout)
    } else if glm_login {
        login_glm(runtime, open, stdout)
    } else if device {
        login_device(runtime, open, stdout)
    } else {
        login_code(runtime, open, manual_code, stdout)
    }
}

fn save_login(
    runtime: &Runtime,
    token: StoredToken,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32 {
    if let Err(err) = runtime.save_token(&token) {
        let _ = writeln!(stderr, "agent-evolution auth: save token: {err}");
        return EXIT_FAILURE;
    }
    let _ = writeln!(
        stdout,
        "logged in; token stored in {}",
        runtime.token_file().display()
    );
    EXIT_OK
}

fn login_api_key(
    runtime: &Runtime,
    stdout: &mut dyn Write,
) -> std::result::Result<StoredToken, String> {
    let key = std::env::var("AGENT_EVOLUTION_API_KEY").unwrap_or_default();
    login_api_key_value(runtime, key.trim(), stdout)
}

fn login_api_key_value(
    runtime: &Runtime,
    key: &str,
    stdout: &mut dyn Write,
) -> std::result::Result<StoredToken, String> {
    if key.is_empty() {
        return Err(
            "API-key line: set AGENT_EVOLUTION_API_KEY to the provider key, then rerun `agent-evolution auth login`"
                .to_string(),
        );
    }
    let preset = runtime.preset();
    let Some(line) = agent_evolution_config::subscription::find(&preset) else {
        return Err(format!("{preset} is not a built-in subscription line"));
    };
    if !line.is_api_key() {
        return Err(format!(
            "{preset} is not an API-key line; use its browser/device login or import its token"
        ));
    }
    let _ = writeln!(stdout, "storing API key for {}", line.id);
    Ok(StoredToken {
        access_token: key.to_string(),
        token_type: "Bearer".to_string(),
        preset: line.id.to_string(),
        base_url: line.base_url.to_string(),
        ..StoredToken::default()
    })
}

fn login_device(
    runtime: &Runtime,
    open: bool,
    stdout: &mut dyn Write,
) -> std::result::Result<StoredToken, String> {
    let start = runtime.device_start()?;
    let url = if start.verification_uri_complete.is_empty() {
        start.verification_uri.clone()
    } else {
        start.verification_uri_complete.clone()
    };
    if url.is_empty() {
        return Err("device authorization returned no verification URI".to_string());
    }
    let _ = writeln!(stdout, "open: {url}");
    if !start.user_code.is_empty() {
        let _ = writeln!(stdout, "code: {}", start.user_code);
    }
    let _ = stdout.flush();
    if open {
        let _ = open_browser(&url);
    }
    runtime.poll_device(&start)
}

fn login_workbuddy(
    runtime: &Runtime,
    open: bool,
    stdout: &mut dyn Write,
) -> std::result::Result<StoredToken, String> {
    let intl = runtime.config.region.trim().eq_ignore_ascii_case("intl");
    let (backend, domain) = if intl {
        (
            WORKBUDDY_INTL_BACKEND.to_string(),
            WORKBUDDY_INTL_DOMAIN.to_string(),
        )
    } else {
        (
            WORKBUDDY_CN_BACKEND.to_string(),
            WORKBUDDY_CN_DOMAIN.to_string(),
        )
    };
    let headers = workbuddy_login_headers(&domain, &backend);
    let response = runtime.post_json_with_headers(
        &format!("{backend}/v2/plugin/auth/state?platform=cli"),
        b"{}",
        &headers,
    )?;
    let text = response.text();
    if !response.is_success() {
        return Err(format!(
            "WorkBuddy login start HTTP {}: {}",
            response.status,
            clip(&text)
        ));
    }
    let root: serde_json::Value = serde_json::from_str(&text)
        .map_err(|_| format!("WorkBuddy login returned non-JSON: {}", clip(&text)))?;
    let code = root.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
    if code != 0 {
        return Err(format!(
            "WorkBuddy login start failed ({code}): {}",
            root.get("msg")
                .and_then(|v| v.as_str())
                .unwrap_or("no detail")
        ));
    }
    let data = root.get("data").unwrap_or(&root);
    let state = string_field(data, &["state"]);
    let auth_url = string_field(data, &["authUrl", "auth_url", "url"]);
    if state.is_empty() || auth_url.is_empty() {
        return Err("WorkBuddy login start returned no state/authUrl".to_string());
    }
    let _ = writeln!(stdout, "open: {auth_url}");
    let _ = writeln!(stdout, "region: {}", if intl { "intl" } else { "cn" });
    let _ = stdout.flush();
    if open {
        let _ = open_browser(auth_url);
    }
    let deadline = Instant::now() + WORKBUDDY_LOGIN_TIMEOUT;
    let token_url = format!(
        "{backend}/v2/plugin/auth/token?platform=cli&state={}",
        encode_query(state)
    );
    loop {
        if Instant::now() >= deadline {
            return Err("WorkBuddy authorization timed out".to_string());
        }
        std::thread::sleep(WORKBUDDY_POLL_INTERVAL);
        let response = match runtime.get_with_headers(&token_url, &headers) {
            Ok(response) => response,
            Err(_) => continue,
        };
        let text = response.text();
        let root: serde_json::Value = match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(_) => continue,
        };
        let code = root.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
        // 11217 is the plugin's "authorization not finished yet"; every
        // transport hiccup above is retried the same way.
        if code == 11217 {
            continue;
        }
        if !response.is_success() {
            return Err(format!(
                "WorkBuddy token poll HTTP {}: {}",
                response.status,
                clip(&text)
            ));
        }
        if code != 0 {
            return Err(format!(
                "WorkBuddy token poll failed ({code}): {}",
                root.get("msg")
                    .and_then(|v| v.as_str())
                    .unwrap_or("no detail")
            ));
        }
        let mut token = parse_workbuddy_credential(&text, &backend, &domain)?;
        if token.expires_at == 0 {
            token.expires_at = unix_now() + 3600;
        }
        if token.account_id.is_empty() {
            if let Some((uid, nickname)) = runtime.workbuddy_account(&token) {
                if !uid.is_empty() {
                    token.account_id = uid;
                } else if !nickname.is_empty() {
                    token.account_id = nickname;
                }
            }
        }
        if !token.account_id.is_empty() {
            let _ = writeln!(stdout, "account: {}", token.account_id);
        }
        return Ok(token);
    }
}

fn login_glm(
    runtime: &Runtime,
    open: bool,
    stdout: &mut dyn Write,
) -> std::result::Result<StoredToken, String> {
    let region = if runtime.config.region.trim().eq_ignore_ascii_case("intl") {
        "intl"
    } else {
        "cn"
    };
    let flow = runtime.glm_init(GLM_OAUTH_BASE, region)?;
    let _ = writeln!(stdout, "open: {}", flow.authorize_url);
    let _ = stdout.flush();
    if open {
        let _ = open_browser(&flow.authorize_url);
    }

    let now = Instant::now();
    let upstream_deadline = flow.expires_at.saturating_sub(unix_now()).max(1) as u64;
    let deadline = now + GLM_LOGIN_TIMEOUT.min(Duration::from_secs(upstream_deadline));
    let interval = Duration::from_secs(flow.poll_interval_sec.max(1) as u64);
    let auth = loop {
        if Instant::now() >= deadline {
            return Err("GLM browser authorization timed out".to_string());
        }
        std::thread::sleep(interval);
        if let Some(auth) = runtime.glm_poll(GLM_OAUTH_BASE, &flow, region)? {
            break auth;
        }
    };
    let _ = writeln!(stdout, "browser: authorized; exchanging Coding Plan key");
    let _ = stdout.flush();

    let business = if region == "intl" {
        GLM_INTL_BUSINESS
    } else {
        GLM_CN_BUSINESS
    };
    let coding_plan_key = runtime.glm_exchange(business, region, &auth.access_token)?;
    let base_url = agent_evolution_config::subscription::find(&runtime.preset())
        .map(|line| line.base_url)
        .unwrap_or("");
    let account = if !auth.email.is_empty() {
        auth.email.as_str()
    } else if !auth.name.is_empty() {
        auth.name.as_str()
    } else {
        auth.user_id.as_str()
    };
    if !account.is_empty() {
        let _ = writeln!(stdout, "account: {account}");
    }
    Ok(StoredToken {
        access_token: coding_plan_key,
        // Keep the OAuth token so a future re-exchange does not need the
        // browser again. It is not an RFC 6749 refresh token.
        refresh_token: auth.access_token,
        expires_at: 0,
        token_type: "Bearer".to_string(),
        scope: "glm-coding-plan".to_string(),
        preset: runtime.preset(),
        account_id: account.to_string(),
        client_id: String::new(),
        base_url: base_url.to_string(),
        domain: String::new(),
        backend: String::new(),
    })
}

fn login_github_copilot(
    runtime: &Runtime,
    open: bool,
    stdout: &mut dyn Write,
) -> std::result::Result<StoredToken, String> {
    let start = runtime.device_start()?;
    let url = if start.verification_uri_complete.is_empty() {
        start.verification_uri.clone()
    } else {
        start.verification_uri_complete.clone()
    };
    if url.is_empty() {
        return Err("device authorization returned no verification URI".to_string());
    }
    let _ = writeln!(stdout, "open: {url}");
    if !start.user_code.is_empty() {
        let _ = writeln!(stdout, "code: {}", start.user_code);
    }
    let _ = stdout.flush();
    if open {
        let _ = open_browser(&url);
    }
    let github = runtime.poll_device(&start)?;
    let _ = writeln!(stdout, "github: authorized; exchanging Copilot token");
    let _ = stdout.flush();
    runtime.exchange_copilot_token(&github.access_token, &github)
}

fn login_codex_device(
    runtime: &Runtime,
    open: bool,
    stdout: &mut dyn Write,
) -> std::result::Result<StoredToken, String> {
    // OpenAI's device flow is not RFC 8628: it returns `{device_auth_id,
    // user_code, interval}` and the poll hands back an authorization code plus
    // verifier, which is then exchanged with a server-side redirect URI.
    let start_url = if runtime.config.device_authorization_url.trim().is_empty() {
        "https://auth.openai.com/api/accounts/deviceauth/usercode"
    } else {
        runtime.config.device_authorization_url.trim()
    };
    let verify_url = if runtime.config.device_verification_url.trim().is_empty() {
        "https://auth.openai.com/codex/device".to_string()
    } else {
        runtime.config.device_verification_url.trim().to_string()
    };
    let bytes = serde_json::to_vec(&json!({
        "client_id": runtime.config.client_id.trim(),
    }))
    .map_err(|err| format!("encode device request: {err}"))?;
    let response = runtime
        .post_json_raw(start_url, &bytes)
        .map_err(|err| format!("device authorization: {err}"))?;
    let text = response.text();
    if !response.is_success() {
        return Err(format!(
            "device authorization HTTP {}: {}",
            response.status,
            clip(&text)
        ));
    }
    let start: serde_json::Value = serde_json::from_str(&text)
        .map_err(|_| format!("device authorization returned non-JSON: {}", clip(&text)))?;
    let device_id = start
        .get("device_auth_id")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            format!(
                "device authorization missing device_auth_id: {}",
                clip(&text)
            )
        })?;
    let user_code = start
        .get("user_code")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("device authorization missing user_code: {}", clip(&text)))?;
    let interval = start
        .get("interval")
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        })
        .unwrap_or(5)
        .max(1) as u64;
    let _ = writeln!(stdout, "open: {verify_url}");
    let _ = writeln!(stdout, "code: {user_code}");
    let _ = stdout.flush();
    if open {
        let _ = open_browser(&verify_url);
    }

    let token_url = if runtime.config.device_token_url.trim().is_empty() {
        "https://auth.openai.com/api/accounts/deviceauth/token"
    } else {
        runtime.config.device_token_url.trim()
    };
    let deadline = Instant::now() + Duration::from_secs(15 * 60);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_secs(interval));
        let bytes = serde_json::to_vec(&json!({
            "device_auth_id": device_id,
            "user_code": user_code,
        }))
        .map_err(|err| format!("encode device poll: {err}"))?;
        let response = runtime
            .post_json_raw(token_url, &bytes)
            .map_err(|err| format!("device token poll: {err}"))?;
        let text = response.text();
        if response.status == 403 || response.status == 404 {
            continue;
        }
        if !response.is_success() {
            let pending = serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|v| {
                    v.get("error")
                        .and_then(|e| e.get("code").or(Some(e)))
                        .and_then(|c| c.as_str().map(str::to_string))
                })
                .is_some_and(|code| code == "deviceauth_authorization_pending");
            if !pending {
                return Err(format!(
                    "device token poll HTTP {}: {}",
                    response.status,
                    clip(&text)
                ));
            }
            continue;
        }
        let value: serde_json::Value = serde_json::from_str(&text)
            .map_err(|_| format!("device token poll returned non-JSON: {}", clip(&text)))?;
        let code = value
            .get("authorization_code")
            .and_then(|v| v.as_str())
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                format!(
                    "device token poll missing authorization_code: {}",
                    clip(&text)
                )
            })?;
        let verifier = value
            .get("code_verifier")
            .and_then(|v| v.as_str())
            .filter(|v| !v.is_empty())
            .ok_or_else(|| format!("device token poll missing code_verifier: {}", clip(&text)))?;
        return runtime.exchange_codex(
            code,
            verifier,
            "https://auth.openai.com/deviceauth/callback",
        );
    }
    Err("device authorization timed out".to_string())
}

impl Runtime {
    fn exchange_codex(
        &self,
        code: &str,
        verifier: &str,
        redirect_uri: &str,
    ) -> std::result::Result<StoredToken, String> {
        let fields = [
            ("grant_type", "authorization_code"),
            ("client_id", self.config.client_id.trim()),
            ("code", code),
            ("code_verifier", verifier),
            ("redirect_uri", redirect_uri),
        ];
        let body = form_encode(&fields);
        let response = self
            .post_form_raw(self.config.token_url.trim(), &body)
            .map_err(|err| format!("code exchange: {err}"))?;
        self.token_from_json(&response.text(), "", &StoredToken::default())
    }
}

fn login_code(
    runtime: &Runtime,
    open: bool,
    manual: bool,
    stdout: &mut dyn Write,
) -> std::result::Result<StoredToken, String> {
    if manual {
        return login_manual_code(runtime, open, stdout);
    }
    let redirect = if runtime.config.redirect_uri.trim().is_empty() {
        "http://127.0.0.1:0/callback".to_string()
    } else {
        runtime.config.redirect_uri.trim().to_string()
    };
    let mut redirect_url = Redirect::parse(&redirect)?;
    if runtime.preset() == "openrouter" {
        // OpenRouter sends no state; an unguessable path is what keeps a stray
        // local request from completing the sign-in.
        redirect_url.path = format!("/oauth/callback/{}", random_token(12)?);
    }
    let listener = TcpListener::bind((redirect_url.host.as_str(), redirect_url.port))
        .map_err(|err| format!("bind {redirect}: {err}"))?;
    let actual = listener
        .local_addr()
        .map_err(|err| format!("local address: {err}"))?;
    redirect_url.port = actual.port();
    let redirect_uri = redirect_url.to_string();
    listener
        .set_nonblocking(true)
        .map_err(|err| format!("nonblocking listener: {err}"))?;

    let verifier = random_token(32)?;
    let challenge = base64url(&agent_evolution_core::sha256_bytes(verifier.as_bytes()));
    // Anthropic's flow uses the PKCE verifier as `state`; the token endpoint
    // expects that exact value back. Other providers use an independent state.
    let state = if runtime.preset() == "anthropic" {
        verifier.clone()
    } else {
        random_token(16)?
    };
    let url = authorize_url(runtime, &redirect_uri, &state, &challenge);
    let _ = writeln!(stdout, "open: {url}");
    let _ = stdout.flush();
    if open {
        let _ = open_browser(&url);
    }

    let expected_state = if runtime.preset() == "openrouter" {
        ""
    } else {
        state.as_str()
    };
    let code = wait_for_code(&listener, &redirect_url.path, expected_state)?;
    runtime.exchange_code(&code, &redirect_uri, &verifier, &state)
}

/// Build the provider's authorization URL. Both the loopback and copy-code
/// flows use the same parameters; only `redirect_uri` differs.
fn authorize_url(runtime: &Runtime, redirect_uri: &str, state: &str, challenge: &str) -> String {
    let mut url = if runtime.preset() == "openrouter" {
        // OpenRouter uses `callback_url`, sends no `state`, and has no client
        // id; the PKCE verifier is the proof that the callback belongs to us.
        format!(
            "{}?callback_url={}&code_challenge={}&code_challenge_method=S256",
            runtime.config.authorize_url.trim(),
            url_encode(redirect_uri),
            url_encode(challenge)
        )
    } else {
        let mut url = format!(
            "{}?response_type=code&redirect_uri={}&state={}&code_challenge={}&code_challenge_method=S256",
            runtime.config.authorize_url.trim(),
            url_encode(redirect_uri),
            url_encode(state),
            url_encode(challenge)
        );
        if !runtime.config.client_id.trim().is_empty() {
            url.push_str("&client_id=");
            url.push_str(&url_encode(runtime.config.client_id.trim()));
        }
        if runtime.preset() == "anthropic" {
            url.push_str("&code=true");
        }
        if runtime.preset() == "openai-codex" {
            url.push_str(
                "&id_token_add_organizations=true&codex_cli_simplified_flow=true&originator=agent-evolution",
            );
        }
        url
    };
    if !runtime.config.scope.trim().is_empty() && runtime.preset() != "openrouter" {
        url.push_str(&format!(
            "&scope={}",
            url_encode(runtime.config.scope.trim())
        ));
    }
    if !runtime.config.audience.trim().is_empty() {
        url.push_str(&format!(
            "&audience={}",
            url_encode(runtime.config.audience.trim())
        ));
    }
    url
}

fn login_manual_code(
    runtime: &Runtime,
    open: bool,
    stdout: &mut dyn Write,
) -> std::result::Result<StoredToken, String> {
    if runtime.preset() == "openrouter" {
        return Err("OpenRouter does not use the authorization-code copy flow".to_string());
    }
    let redirect_uri = if runtime.preset() == "anthropic" {
        ANTHROPIC_MANUAL_REDIRECT.to_string()
    } else if runtime.config.redirect_uri.trim().is_empty() {
        return Err("--manual-code needs oauth.redirectUri for a non-Anthropic preset".to_string());
    } else {
        runtime.config.redirect_uri.trim().to_string()
    };
    let verifier = random_token(32)?;
    let challenge = base64url(&agent_evolution_core::sha256_bytes(verifier.as_bytes()));
    // Anthropic uses the verifier as `state`, exactly as in the loopback flow.
    let state = if runtime.preset() == "anthropic" {
        verifier.clone()
    } else {
        random_token(16)?
    };
    let url = authorize_url(runtime, &redirect_uri, &state, &challenge);
    let _ = writeln!(stdout, "open: {url}");
    let _ = writeln!(
        stdout,
        "paste: the code shown by the provider, as code#state or a full callback URL"
    );
    let _ = stdout.flush();
    if open {
        let _ = open_browser(&url);
    }
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|err| format!("read pasted code: {err}"))?;
    let (code, pasted_state) = parse_manual_authorization(line.trim())?;
    if !state.is_empty() && !pasted_state.is_empty() && pasted_state != state {
        return Err("pasted state did not match; refusing the code".to_string());
    }
    runtime.exchange_code(&code, &redirect_uri, &verifier, &state)
}

/// Parse the several shapes providers show after a copy-code login:
/// `code`, `code#state`, `code=...&state=...`, or a full callback URL.
fn parse_manual_authorization(input: &str) -> std::result::Result<(String, String), String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("no code pasted".to_string());
    }
    if input.contains("code=") || input.contains("state=") || input.contains('?') {
        let query = input.split_once('?').map(|(_, q)| q).unwrap_or(input);
        let mut code = String::new();
        let mut state = String::new();
        for pair in query.split('&') {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            match key {
                "code" => code = percent_decode(value),
                "state" => state = percent_decode(value),
                _ => {}
            }
        }
        if code.is_empty() {
            return Err("the pasted callback has no code".to_string());
        }
        return Ok((code, state));
    }
    if let Some((code, state)) = input.split_once('#') {
        let code = code.trim();
        if !code.is_empty() {
            return Ok((percent_decode(code), percent_decode(state.trim())));
        }
    }
    Ok((percent_decode(input), String::new()))
}

impl Runtime {
    fn exchange_code(
        &self,
        code: &str,
        redirect_uri: &str,
        verifier: &str,
        state: &str,
    ) -> std::result::Result<StoredToken, String> {
        if self.preset() == "openrouter" {
            let body = json!({
                "code": code,
                "code_verifier": verifier,
                "code_challenge_method": "S256",
            });
            let bytes =
                serde_json::to_vec(&body).map_err(|err| format!("encode token body: {err}"))?;
            let response = self
                .post_json_raw(self.config.token_url.trim(), &bytes)
                .map_err(|err| format!("code exchange: {err}"))?;
            let text = response.text();
            let value: serde_json::Value = serde_json::from_str(&text)
                .map_err(|_| format!("token endpoint returned non-JSON: {}", clip(&text)))?;
            let key = value
                .get("key")
                .and_then(|key| key.as_str())
                .filter(|key| !key.is_empty())
                .ok_or_else(|| format!("token endpoint returned no key: {}", clip(&text)))?;
            return Ok(StoredToken {
                access_token: key.to_string(),
                token_type: "Bearer".to_string(),
                preset: "openrouter".to_string(),
                ..StoredToken::default()
            });
        }
        if self.config.token_style() == "json" {
            let mut body = json!({
                "grant_type": "authorization_code",
                "code": code,
                "redirect_uri": redirect_uri,
                "client_id": self.config.client_id.trim(),
                "code_verifier": verifier,
                "state": state,
            });
            if !self.config.client_secret.trim().is_empty() {
                body["client_secret"] = json!(self.config.client_secret.trim());
            }
            return self.exchange_json(body, "", &StoredToken::default());
        }
        let fields = [
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect_uri),
            ("client_id", self.config.client_id.trim()),
            ("code_verifier", verifier),
        ];
        let mut body = form_encode(&fields);
        if !self.config.client_secret.trim().is_empty() {
            body.push_str("&client_secret=");
            body.push_str(&url_encode(self.config.client_secret.trim()));
        }
        let response = self
            .post_form_raw(self.config.token_url.trim(), &body)
            .map_err(|err| format!("code exchange: {err}"))?;
        self.token_from_json(&response.text(), "", &StoredToken::default())
    }
}

pub(crate) fn wait_for_code(
    listener: &TcpListener,
    path: &str,
    expected_state: &str,
) -> std::result::Result<String, String> {
    let deadline = Instant::now() + CALLBACK_TIMEOUT;
    while Instant::now() < deadline {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let request = read_http_head(&mut stream);
                let first = request.lines().next().unwrap_or("");
                let target = first.split_whitespace().nth(1).unwrap_or("");
                let (got_path, query) = target.split_once('?').unwrap_or((target, ""));
                if got_path != path {
                    respond(&mut stream, 404, "Not found");
                    continue;
                }
                let mut code = None;
                let mut state = None;
                let mut error = None;
                for pair in query.split('&') {
                    let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
                    match key {
                        "code" => code = Some(percent_decode(value)),
                        "state" => state = Some(percent_decode(value)),
                        "error" => error = Some(percent_decode(value)),
                        _ => {}
                    }
                }
                if error.is_some() {
                    respond(&mut stream, 400, "Authorization was denied.");
                    return Err(format!(
                        "authorization denied: {}",
                        error.unwrap_or_default()
                    ));
                }
                if !expected_state.is_empty() && state.as_deref() != Some(expected_state) {
                    respond(&mut stream, 400, "State mismatch.");
                    return Err("callback state did not match; refusing the code".to_string());
                }
                let Some(code) = code.filter(|c| !c.is_empty()) else {
                    respond(&mut stream, 400, "No code in callback.");
                    continue;
                };
                respond(&mut stream, 200, "You can close this window.");
                return Ok(code);
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(err) => return Err(format!("accept callback: {err}")),
        }
    }
    Err("timed out waiting for the browser callback".to_string())
}

pub(crate) fn read_http_head(stream: &mut TcpStream) -> String {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut bytes = Vec::new();
    let mut buf = [0u8; 1024];
    while bytes.len() < 16 * 1024 {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                bytes.extend_from_slice(&buf[..n]);
                if bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

pub(crate) fn respond(stream: &mut TcpStream, status: u16, message: &str) {
    let body = format!("<!doctype html><meta charset=\"utf-8\"><p>{message}</p>");
    let reason = if status == 200 { "OK" } else { "Bad Request" };
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
}

fn status(runtime: &Runtime, stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    match runtime.load_token() {
        Ok(token) if token.access_token.is_empty() => {
            let _ = writeln!(stdout, "not logged in ({})", runtime.token_file().display());
            EXIT_OK
        }
        Ok(token) => {
            let expiry = if token.expires_at == 0 {
                "no stated expiry".to_string()
            } else if token.expires_at <= unix_now() {
                format!("expired at {}", format_unix(token.expires_at))
            } else {
                format!("expires at {}", format_unix(token.expires_at))
            };
            let scope = if token.scope.is_empty() {
                String::new()
            } else {
                format!(" scope={}", token.scope)
            };
            let _ = writeln!(
                stdout,
                "logged in; {expiry}{scope}; token {}",
                runtime.token_file().display()
            );
            EXIT_OK
        }
        Err(message) => {
            let _ = writeln!(stderr, "agent-evolution auth: {message}");
            EXIT_FAILURE
        }
    }
}

fn logout(runtime: &Runtime, stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    let shown = runtime.token_file().to_path_buf();
    match runtime.remove_tokens() {
        Ok(0) => {
            let _ = writeln!(stdout, "not logged in");
            EXIT_OK
        }
        Ok(_) => {
            let _ = writeln!(stdout, "logged out; removed {}", shown.display());
            EXIT_OK
        }
        Err(err) => {
            let _ = writeln!(stderr, "agent-evolution auth: {err}");
            EXIT_FAILURE
        }
    }
}

struct Redirect {
    host: String,
    port: u16,
    path: String,
}

impl Redirect {
    fn parse(value: &str) -> std::result::Result<Self, String> {
        let rest = value
            .strip_prefix("http://")
            .ok_or_else(|| "oauth.redirectUri must start with http://".to_string())?;
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let (host, port) = authority
            .rsplit_once(':')
            .ok_or_else(|| "oauth.redirectUri needs an explicit port".to_string())?;
        if host != "127.0.0.1" && host != "localhost" {
            return Err("oauth.redirectUri host must be 127.0.0.1 or localhost".to_string());
        }
        let port = port
            .parse::<u16>()
            .map_err(|_| "oauth.redirectUri port is invalid".to_string())?;
        Ok(Self {
            host: host.to_string(),
            port,
            path: format!("/{path}"),
        })
    }

    fn to_uri(&self) -> String {
        format!("http://{}:{}{}", self.host, self.port, self.path)
    }
}

impl std::fmt::Display for Redirect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.to_uri())
    }
}

fn workbuddy_backend_for_domain(domain: &str) -> String {
    let value = domain.trim().to_ascii_lowercase();
    let intl = value.ends_with(".workbuddy.ai") || value.ends_with(".codebuddy.ai");
    if !intl {
        return WORKBUDDY_CN_BACKEND.to_string();
    }
    let parts: Vec<&str> = value.split('.').collect();
    if parts.len() < 2 {
        return WORKBUDDY_INTL_BACKEND.to_string();
    }
    format!(
        "https://www.{}.{}",
        parts[parts.len() - 2],
        parts[parts.len() - 1]
    )
}

fn workbuddy_backend_and_domain(token: &StoredToken) -> (String, String) {
    let domain = if token.domain.trim().is_empty() {
        WORKBUDDY_CN_DOMAIN.to_string()
    } else {
        token.domain.trim().to_ascii_lowercase()
    };
    let backend = if token.backend.trim().is_empty() {
        workbuddy_backend_for_domain(&domain)
    } else {
        token.backend.trim().trim_end_matches('/').to_string()
    };
    (backend, domain)
}

fn workbuddy_refresh_source(domain: &str) -> &'static str {
    if domain
        .trim()
        .to_ascii_lowercase()
        .ends_with(".workbuddy.ai")
    {
        "workbuddy"
    } else {
        "plugin"
    }
}

fn workbuddy_headers(token: &StoredToken, domain: &str, backend: &str) -> Vec<(String, String)> {
    let intl = domain.ends_with(".workbuddy.ai") || domain.ends_with(".codebuddy.ai");
    let mut headers = vec![
        ("Accept".to_string(), "application/json".to_string()),
        (
            "Authorization".to_string(),
            format!("Bearer {}", token.access_token.trim()),
        ),
        ("x-domain".to_string(), domain.to_string()),
        ("x-product".to_string(), "SaaS".to_string()),
        ("x-ide-name".to_string(), "CodeBuddyIDE".to_string()),
        ("x-requested-with".to_string(), "XMLHttpRequest".to_string()),
        ("user-agent".to_string(), WORKBUDDY_UA.to_string()),
    ];
    if !token.account_id.trim().is_empty() {
        headers.push(("x-user-id".to_string(), token.account_id.clone()));
    }
    if intl {
        headers.push(("origin".to_string(), backend.to_string()));
        headers.push(("referer".to_string(), format!("{backend}/")));
    }
    headers
}

/// The static identity headers a WorkBuddy chat request needs. The bearer
/// token is supplied separately by `token_source`.
pub(crate) fn workbuddy_chat_headers(region: &str) -> Vec<(String, String)> {
    let intl = region.trim().eq_ignore_ascii_case("intl");
    let domain = if intl {
        WORKBUDDY_INTL_DOMAIN
    } else {
        WORKBUDDY_CN_DOMAIN
    };
    let backend = workbuddy_backend_for_domain(domain);
    let mut headers = vec![
        ("x-domain".to_string(), domain.to_string()),
        ("x-product".to_string(), "SaaS".to_string()),
        ("x-ide-name".to_string(), "CodeBuddyIDE".to_string()),
        ("x-requested-with".to_string(), "XMLHttpRequest".to_string()),
        ("user-agent".to_string(), WORKBUDDY_UA.to_string()),
    ];
    if intl {
        headers.push(("origin".to_string(), backend.clone()));
        headers.push(("referer".to_string(), format!("{backend}/")));
        // The international gateway answers 11128 without this group. The
        // values are identifiers, not credentials; a client build gets one
        // stable set.
        headers.extend([
            ("x-conversation-id".to_string(), random_uuid()),
            ("x-conversation-request-id".to_string(), random_uuid()),
            ("x-conversation-message-id".to_string(), random_uuid()),
            ("x-request-id".to_string(), random_uuid()),
            ("acp-connection-id".to_string(), random_uuid()),
        ]);
    }
    headers
}

fn random_uuid() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        bytes[..16].copy_from_slice(&now.to_le_bytes()[..16]);
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    )
}

fn workbuddy_login_headers(domain: &str, backend: &str) -> Vec<(String, String)> {
    let intl = domain.ends_with(".workbuddy.ai") || domain.ends_with(".codebuddy.ai");
    let mut headers = vec![
        ("Accept".to_string(), "application/json".to_string()),
        ("x-domain".to_string(), domain.to_string()),
        ("x-product".to_string(), "SaaS".to_string()),
        ("x-ide-name".to_string(), "CodeBuddyIDE".to_string()),
        ("x-requested-with".to_string(), "XMLHttpRequest".to_string()),
        ("user-agent".to_string(), WORKBUDDY_UA.to_string()),
    ];
    if intl {
        headers.push(("origin".to_string(), backend.to_string()));
        headers.push(("referer".to_string(), format!("{backend}/")));
    }
    headers
}

fn workbuddy_expiry(value: &serde_json::Value) -> i64 {
    let raw = value
        .get("expiresAt")
        .or_else(|| value.get("expires_at"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    if raw > 0 {
        // The browser response carries milliseconds; tolerate seconds too.
        return if raw > 10_000_000_000 {
            raw / 1000
        } else {
            raw
        };
    }
    let seconds = value
        .get("expiresIn")
        .or_else(|| value.get("expires_in"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    if seconds > 0 {
        unix_now() + seconds
    } else {
        0
    }
}

fn string_field<'a>(value: &'a serde_json::Value, names: &[&str]) -> &'a str {
    for name in names {
        if let Some(text) = value.get(*name).and_then(|v| v.as_str()) {
            if !text.trim().is_empty() {
                return text.trim();
            }
        }
    }
    ""
}

fn glm_headers(poll_token: &str) -> Vec<(String, String)> {
    let mut headers = vec![("Accept".to_string(), "application/json".to_string())];
    if !poll_token.trim().is_empty() {
        headers.push((
            "Authorization".to_string(),
            format!("Bearer {}", poll_token.trim()),
        ));
    }
    headers
}

fn glm_auth_headers(authorization: &str) -> Vec<(String, String)> {
    vec![
        ("Authorization".to_string(), authorization.to_string()),
        ("Accept".to_string(), "application/json".to_string()),
    ]
}

/// ZCode wraps successful bodies in `{code,msg,data}` but some deployments put
/// the fields at the top level. Prefer `data` when it is an object.
fn glm_body(root: &serde_json::Value) -> Option<&serde_json::Value> {
    root.get("data")
        .filter(|value| value.is_object())
        .or(Some(root))
}

fn glm_display_name(value: &serde_json::Value) -> &str {
    string_field(
        value,
        &["name", "organizationName", "projectName", "displayName"],
    )
}

/// ZCode's business plane reports some auth failures as HTTP 200 with
/// `code: 401` (or `success: false`). Treat any non-zero code as an error.
fn glm_business_error(root: &serde_json::Value) -> Option<String> {
    let code = match root.get("code") {
        Some(serde_json::Value::Number(n)) => n.as_i64(),
        Some(serde_json::Value::String(s)) => s.trim().parse::<i64>().ok(),
        _ => None,
    };
    if matches!(code, Some(0) | Some(200)) || code.is_none() {
        return None;
    }
    let message = string_field(root, &["msg", "message"]);
    Some(format!(
        "code {} {}",
        code.expect("checked non-zero"),
        message
    ))
}

/// Parse the WorkBuddy browser-login or refresh payload. Both wrap the auth
/// block under `data`; older builds put it at the top level.
fn parse_workbuddy_credential(
    text: &str,
    fallback_backend: &str,
    fallback_domain: &str,
) -> std::result::Result<StoredToken, String> {
    let root: serde_json::Value = serde_json::from_str(text)
        .map_err(|_| format!("WorkBuddy returned non-JSON: {}", clip(text)))?;
    let code = root.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
    if code != 0 {
        let message = root
            .get("msg")
            .and_then(|v| v.as_str())
            .unwrap_or("no detail");
        return Err(format!(
            "WorkBuddy rejected the token request ({code}): {message}"
        ));
    }
    let data = root.get("data").unwrap_or(&root);
    let auth = data.get("auth").unwrap_or(data);
    let access_token = string_field(auth, &["accessToken", "access_token", "token"]);
    let access_token = if access_token.is_empty() {
        string_field(data, &["accessToken", "access_token", "token"])
    } else {
        access_token
    };
    if access_token.is_empty() {
        return Err("WorkBuddy response has no access token".to_string());
    }
    let refresh_token = string_field(auth, &["refreshToken", "refresh_token"]);
    let refresh_token = if refresh_token.is_empty() {
        string_field(data, &["refreshToken", "refresh_token"])
    } else {
        refresh_token
    };
    let domain = string_field(auth, &["domain"]);
    let domain = if domain.is_empty() {
        let from_data = string_field(data, &["domain"]);
        if from_data.is_empty() {
            fallback_domain
        } else {
            from_data
        }
    } else {
        domain
    };
    let backend = if domain == fallback_domain {
        fallback_backend.trim_end_matches('/').to_string()
    } else {
        workbuddy_backend_for_domain(domain)
    };
    let account = data
        .get("account")
        .or_else(|| auth.get("account"))
        .or_else(|| data.get("user"))
        .or_else(|| auth.get("user"));
    let account_id = account
        .map(|value| string_field(value, &["uid", "uin"]))
        .unwrap_or("");
    let account_id = if account_id.is_empty() {
        string_field(data, &["uid", "uin"])
    } else {
        account_id
    };
    Ok(StoredToken {
        access_token: access_token.to_string(),
        refresh_token: refresh_token.to_string(),
        expires_at: workbuddy_expiry(auth).max(workbuddy_expiry(data)),
        token_type: "Bearer".to_string(),
        preset: "workbuddy".to_string(),
        account_id: account_id.to_string(),
        base_url: format!("{}/v2", backend.trim_end_matches('/')),
        domain: domain.to_string(),
        backend,
        ..StoredToken::default()
    })
}

fn encode_query(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(byte));
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub(crate) fn open_browser(url: &str) -> std::result::Result<(), String> {
    #[cfg(windows)]
    let status = {
        // `cmd /C` parses `&` as a command separator even when it is part of a
        // URL, so the URL must arrive quoted.
        let quoted = format!("\"{url}\"");
        std::process::Command::new("cmd")
            .args(["/C", "start", "", quoted.as_str()])
            .status()
    };
    #[cfg(target_os = "macos")]
    let status = std::process::Command::new("open").arg(url).status();
    #[cfg(all(unix, not(target_os = "macos")))]
    let status = std::process::Command::new("xdg-open").arg(url).status();
    match status {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("browser opener exited {status}")),
        Err(err) => Err(format!("start browser: {err}")),
    }
}

pub(crate) fn random_token(bytes: usize) -> std::result::Result<String, String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|err| format!("random: {err}"))?;
    Ok(base64url(&buf))
}

/// Lowercase hex. ZCode's poll token is validated as 64 hex characters; a
/// 43-character base64url value is rejected as `invalid_flow`.
fn random_hex(bytes: usize) -> std::result::Result<String, String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|err| format!("random: {err}"))?;
    let mut out = String::with_capacity(bytes * 2);
    for byte in buf {
        out.push_str(&format!("{byte:02x}"));
    }
    Ok(out)
}

pub(crate) fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = chunk[0];
        let b = chunk.get(1).copied().unwrap_or(0);
        let c = chunk.get(2).copied().unwrap_or(0);
        out.push(char::from(ALPHABET[usize::from(a >> 2)]));
        out.push(char::from(
            ALPHABET[usize::from(((a & 0x03) << 4) | (b >> 4))],
        ));
        if chunk.len() > 1 {
            out.push(char::from(
                ALPHABET[usize::from(((b & 0x0f) << 2) | (c >> 6))],
            ));
        }
        if chunk.len() > 2 {
            out.push(char::from(ALPHABET[usize::from(c & 0x3f)]));
        }
    }
    out
}

/// Decode the unpadded base64url payload of a JWT.
pub(crate) fn base64url_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0u32;
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => u32::from(byte - b'A'),
            b'a'..=b'z' => u32::from(byte - b'a') + 26,
            b'0'..=b'9' => u32::from(byte - b'0') + 52,
            b'-' => 62,
            b'_' => 63,
            b'=' => break,
            _ => return None,
        };
        acc = (acc << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// OpenAI Codex puts the ChatGPT account id in an id/access-token claim rather
/// than in the token response body.
fn jwt_chatgpt_account(token: &str) -> Option<String> {
    let payload = token.split('.').nth(1)?;
    let bytes = base64url_decode(payload)?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    value
        .get(CHATGPT_AUTH_CLAIM)?
        .get("chatgpt_account_id")?
        .as_str()
        .filter(|id| !id.is_empty())
        .map(str::to_string)
}

pub(crate) fn form_encode(fields: &[(&str, &str)]) -> String {
    fields
        .iter()
        .map(|(key, value)| format!("{}={}", url_encode(key), url_encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

pub(crate) fn url_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(byte));
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub(crate) fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_digit(bytes[i + 1]), hex_digit(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn format_unix(secs: i64) -> String {
    let (year, month, day, hour, minute, second) = crate::civil_from_epoch(secs);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC")
}

fn clip(text: &str) -> String {
    let one_line = text.replace(['\r', '\n'], " ");
    let mut out: String = one_line.chars().take(300).collect();
    if one_line.chars().count() > 300 {
        out.push('…');
    }
    out
}

#[cfg(unix)]
pub(crate) fn restrict_permissions(path: &Path) -> std::result::Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .map_err(|err| format!("chmod {}: {err}", path.display()))
}

#[cfg(not(unix))]
pub(crate) fn restrict_permissions(_path: &Path) -> std::result::Result<(), String> {
    Ok(())
}

/// Encrypt token bytes with the current Windows user's DPAPI key. On other
/// platforms the bytes are stored as-is and protected by file mode 0600.
#[cfg(windows)]
#[allow(unsafe_code)]
pub(crate) fn protect(data: &[u8], _path: &Path) -> std::result::Result<Vec<u8>, String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    // SAFETY: both blobs point at live buffers for the duration of the call;
    // DPAPI allocates `output.pbData` and we copy it before LocalFree.
    let ok = unsafe {
        CryptProtectData(
            &input,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 {
        return Err(format!(
            "DPAPI CryptProtectData failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    let mut sealed = DPAPI_MAGIC.to_vec();
    // SAFETY: DPAPI returned a buffer of `cbData` bytes.
    sealed.extend_from_slice(unsafe {
        std::slice::from_raw_parts(output.pbData, output.cbData as usize)
    });
    unsafe {
        LocalFree(output.pbData as *mut core::ffi::c_void);
    }
    Ok(sealed)
}

#[cfg(not(windows))]
pub(crate) fn protect(data: &[u8], _path: &Path) -> std::result::Result<Vec<u8>, String> {
    Ok(data.to_vec())
}

#[cfg(windows)]
#[allow(unsafe_code)]
pub(crate) fn unprotect(data: &[u8], path: &Path) -> std::result::Result<Vec<u8>, String> {
    if !data.starts_with(DPAPI_MAGIC) {
        // Pre-DPAPI files are plain JSON; keep reading them.
        return Ok(data.to_vec());
    }
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };
    let sealed = &data[DPAPI_MAGIC.len()..];
    let input = CRYPT_INTEGER_BLOB {
        cbData: sealed.len() as u32,
        pbData: sealed.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    // SAFETY: same contract as CryptProtectData above.
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 {
        return Err(format!(
            "cannot decrypt {} with this Windows account: {}",
            path.display(),
            std::io::Error::last_os_error()
        ));
    }
    // SAFETY: DPAPI returned a buffer of `cbData` bytes.
    let plain =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
    unsafe {
        LocalFree(output.pbData as *mut core::ffi::c_void);
    }
    Ok(plain)
}

#[cfg(not(windows))]
pub(crate) fn unprotect(data: &[u8], path: &Path) -> std::result::Result<Vec<u8>, String> {
    if data.starts_with(DPAPI_MAGIC) {
        return Err(format!(
            "{} is DPAPI-encrypted and can only be read by the Windows account that wrote it",
            path.display()
        ));
    }
    Ok(data.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::thread::JoinHandle;

    fn config(token_url: &str) -> Config {
        let mut cfg = Config::defaults();
        cfg.data_dir = std::env::temp_dir().to_string_lossy().into_owned();
        cfg.oauth = OAuthConfig {
            client_id: "client-1".to_string(),
            token_url: token_url.to_string(),
            authorize_url: "http://127.0.0.1:9/authorize".to_string(),
            scope: "read write".to_string(),
            ..OAuthConfig::default()
        };
        cfg
    }

    /// Serves exactly one request and returns its body to the caller.
    fn serve_once(response: String) -> (String, JoinHandle<String>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .expect("timeout");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut request = String::new();
            let mut content_length = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                if let Some(value) = line
                    .strip_prefix("content-length:")
                    .or_else(|| line.strip_prefix("Content-Length:"))
                {
                    content_length = value.trim().parse().unwrap_or(0);
                }
                request.push_str(&line);
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0u8; content_length];
            let _ = reader.read_exact(&mut body);
            let body = String::from_utf8_lossy(&body).into_owned();
            let _ = stream.write_all(response.as_bytes());
            body
        });
        (format!("http://{addr}/token"), handle)
    }

    fn response(json: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
            json.len()
        )
    }

    /// Serve one request per response and return the raw request heads plus
    /// bodies, so a test can assert paths and form fields.
    fn serve_script(responses: Vec<String>) -> (String, JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handle = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for response in responses {
                let (mut stream, _) = listener.accept().expect("accept");
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .expect("timeout");
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut request = String::new();
                let mut content_length = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    if let Some(value) = line
                        .strip_prefix("content-length:")
                        .or_else(|| line.strip_prefix("Content-Length:"))
                    {
                        content_length = value.trim().parse().unwrap_or(0);
                    }
                    request.push_str(&line);
                    if line == "\r\n" {
                        break;
                    }
                }
                let mut body = vec![0u8; content_length];
                let _ = reader.read_exact(&mut body);
                request.push_str(&String::from_utf8_lossy(&body));
                let _ = stream.write_all(response.as_bytes());
                requests.push(request);
            }
            requests
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn openai_codex_device_flow_extracts_the_account_claim() {
        let jwt = format!(
            "{}.{}.sig",
            base64url(br#"{"alg":"none"}"#),
            base64url(
                r#"{"https://api.openai.com/auth":{"chatgpt_account_id":"acct-42"}}"#.as_bytes()
            )
        );
        let responses = vec![
            response(r#"{"device_auth_id":"dev-1","user_code":"CODE-1","interval":0}"#),
            response(r#"{"authorization_code":"auth-code","code_verifier":"verifier-1"}"#),
            response(&format!(
                r#"{{"access_token":"{jwt}","refresh_token":"refresh-1","expires_in":3600}}"#
            )),
        ];
        let (base, server) = serve_script(responses);
        let mut cfg = config(&format!("{base}/oauth-token"));
        cfg.oauth = OAuthConfig {
            preset: "openai-codex".to_string(),
            device_authorization_url: format!("{base}/usercode"),
            device_token_url: format!("{base}/device-token"),
            token_url: format!("{base}/oauth-token"),
            ..OAuthConfig::default()
        };
        let runtime = Runtime::from_config(&cfg).expect("runtime");
        let mut out = Vec::new();
        let token = login_codex_device(&runtime, false, &mut out).expect("device login");
        assert_eq!(token.access_token, jwt);
        assert_eq!(token.refresh_token, "refresh-1");
        assert_eq!(token.preset, "openai-codex");
        assert_eq!(token.account_id, "acct-42");
        assert_eq!(token.client_id, "app_EMoamEEZ73f0CkXaXp7hrann");
        let stdout = String::from_utf8(out).expect("utf8");
        assert!(stdout.contains("code: CODE-1"), "{stdout}");
        assert!(stdout.contains("auth.openai.com/codex/device"), "{stdout}");
        let requests = server.join().expect("server");
        assert_eq!(requests.len(), 3);
        assert!(requests[0].contains("/usercode"), "{}", requests[0]);
        assert!(requests[0].contains("app_EMoamEEZ73f0CkXaXp7hrann"));
        assert!(requests[1].contains("/device-token"), "{}", requests[1]);
        assert!(requests[1].contains("dev-1"));
        assert!(requests[1].contains("CODE-1"));
        assert!(requests[2].contains("/oauth-token"), "{}", requests[2]);
        assert!(requests[2]
            .contains("redirect_uri=https%3A%2F%2Fauth.openai.com%2Fdeviceauth%2Fcallback"));
    }

    #[test]
    fn minimax_code_device_flow_sends_pkce_and_reuses_the_verifier() {
        let responses = vec![
            response(
                r#"{"device_code":"mm-dev","user_code":"MM-CODE","verification_uri":"https://account.minimax.cn/device","interval":0,"expires_in":600}"#,
            ),
            response(
                r#"{"access_token":"mm-token","refresh_token":"mm-refresh","expires_in":3600,"token_type":"Bearer"}"#,
            ),
        ];
        let (base, server) = serve_script(responses);
        let mut cfg = config(&format!("{base}/token"));
        cfg.oauth = OAuthConfig {
            preset: "minimax-code".to_string(),
            device_authorization_url: format!("{base}/device"),
            token_url: format!("{base}/token"),
            ..OAuthConfig::default()
        };
        let runtime = Runtime::from_config(&cfg).expect("runtime");
        let start = runtime.device_start().expect("device start");
        assert_eq!(start.user_code, "MM-CODE");
        let token = runtime.poll_device(&start).expect("device poll");
        assert_eq!(token.access_token, "mm-token");
        let requests = server.join().expect("server");
        assert_eq!(requests.len(), 2);
        assert!(
            requests[0].contains("code_challenge_method=S256"),
            "{}",
            requests[0]
        );
        assert!(requests[1].contains("code_verifier="), "{}", requests[1]);
        let challenge = requests[0]
            .split("code_challenge=")
            .nth(1)
            .and_then(|rest| rest.split('&').next())
            .expect("challenge");
        let verifier = requests[1]
            .split("code_verifier=")
            .nth(1)
            .and_then(|rest| rest.split('&').next())
            .expect("verifier");
        assert_eq!(
            challenge,
            base64url(&agent_evolution_core::sha256_bytes(verifier.as_bytes()))
        );
    }

    #[test]
    fn glm_coding_plan_walks_the_zcode_flow_and_exchanges_a_key() {
        let expires = unix_now() + 600;
        let responses = vec![
            response(&format!(
                r#"{{"code":0,"data":{{"flow_id":"flow-1","authorize_url":"https://bigmodel.cn/login?appId=zcode","expires_at":{expires},"poll_interval_sec":1}}}}"#
            )),
            response(
                r#"{"code":0,"data":{"status":"ready","bigmodel":{"access_token":"oauth-1"},"user":{"email":"glm@example.com","user_id":"u-1"}}}"#,
            ),
            response(
                r#"{"code":0,"data":{"organizations":[{"id":"org-1","name":"默认机构","projects":[{"id":"proj-1","name":"默认项目"}]}]}}"#,
            ),
            response(
                r#"{"code":0,"data":{"apiKeys":[{"name":"agent-evolution-glm-coding-plan","apiKey":"key-1"}]}}"#,
            ),
            response(r#"{"code":0,"data":{"secretKey":"secret-1"}}"#),
        ];
        let (base, server) = serve_script(responses);
        let mut cfg = config(&format!("{base}/token"));
        cfg.oauth = OAuthConfig {
            preset: "glm-coding-plan".to_string(),
            ..OAuthConfig::default()
        };
        let runtime = Runtime::from_config(&cfg).expect("runtime");
        let flow = runtime.glm_init(&base, "cn").expect("init");
        assert_eq!(flow.flow_id, "flow-1");
        assert_eq!(flow.poll_token.len(), 64);
        let auth = runtime
            .glm_poll(&base, &flow, "cn")
            .expect("poll")
            .expect("ready");
        assert_eq!(auth.access_token, "oauth-1");
        assert_eq!(auth.email, "glm@example.com");
        let key = runtime
            .glm_exchange(&base, "cn", &auth.access_token)
            .expect("exchange");
        assert_eq!(key, "key-1.secret-1");
        let requests = server.join().expect("server");
        assert_eq!(requests.len(), 5);
        assert!(
            requests[0].starts_with("POST /oauth/cli/init"),
            "{}",
            requests[0]
        );
        assert!(
            requests[0].contains(r#""provider":"bigmodel""#),
            "{}",
            requests[0]
        );
        assert!(
            requests[0].contains("Authorization: Bearer "),
            "{}",
            requests[0]
        );
        assert!(
            requests[1].starts_with("GET /oauth/cli/poll/flow-1"),
            "{}",
            requests[1]
        );
        assert!(
            requests[1].contains("Authorization: Bearer "),
            "{}",
            requests[1]
        );
        assert!(requests[2].contains("/api/biz/customer/getCustomerInfo"));
        assert!(
            requests[2].contains("Authorization: oauth-1\r\n"),
            "{}",
            requests[2]
        );
        assert!(requests[3].contains("/organization/org-1/projects/proj-1/api_keys"));
        assert!(requests[4].contains("/api_keys/copy/key-1"));
    }

    #[test]
    fn github_copilot_exchanges_the_github_token_for_a_short_lived_token() {
        let (base, server) = serve_script(vec![response(
            r#"{"token":"copilot-1","expires_at":2000000000,"proxy-ep":"proxy.individual.githubcopilot.com"}"#,
        )]);
        let mut cfg = config(&format!("{base}/github-token"));
        cfg.oauth = OAuthConfig {
            preset: "github-copilot".to_string(),
            device_authorization_url: format!("{base}/device"),
            token_url: format!("{base}/github-token"),
            copilot_token_url: format!("{base}/copilot-token"),
            ..OAuthConfig::default()
        };
        let runtime = Runtime::from_config(&cfg).expect("runtime");
        let token = runtime
            .exchange_copilot_token("gh-token", &StoredToken::default())
            .expect("copilot exchange");
        assert_eq!(token.access_token, "copilot-1");
        assert_eq!(token.refresh_token, "gh-token");
        assert_eq!(token.base_url, "https://api.individual.githubcopilot.com");
        assert_eq!(token.preset, "github-copilot");
        assert!(token.expires_at > unix_now());
        let request = server.join().expect("server").remove(0);
        assert!(request.starts_with("GET /copilot-token"), "{request}");
        assert!(
            request.contains("Authorization: Bearer gh-token"),
            "{request}"
        );
        assert!(
            request.contains("Copilot-Integration-Id: vscode-chat"),
            "{request}"
        );
    }

    #[test]
    fn github_copilot_refresh_reuses_the_github_token() {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-oauth-test-{}",
            random_token(6).unwrap()
        ));
        fs::create_dir_all(&dir).expect("dir");
        let token_file = dir.join("oauth.json");
        fs::write(
            &token_file,
            r#"{"accessToken":"old-copilot","refreshToken":"gh-token","preset":"github-copilot","expiresAt":1}"#,
        )
        .expect("seed");
        let (base, server) = serve_script(vec![response(
            r#"{"token":"new-copilot","expires_at":2000000000,"proxy-ep":"proxy.enterprise.example.com"}"#,
        )]);
        let mut cfg = config(&format!("{base}/github-token"));
        cfg.oauth = OAuthConfig {
            preset: "github-copilot".to_string(),
            token_url: format!("{base}/github-token"),
            copilot_token_url: format!("{base}/copilot-token"),
            token_file: token_file.to_string_lossy().into_owned(),
            ..OAuthConfig::default()
        };
        let runtime = Runtime::from_config(&cfg).expect("runtime");
        assert_eq!(runtime.access_token().expect("token"), "new-copilot");
        let request = server.join().expect("server").remove(0);
        assert!(
            request.contains("Authorization: Bearer gh-token"),
            "{request}"
        );
        let saved = runtime.load_token().expect("saved");
        assert_eq!(saved.refresh_token, "gh-token");
        assert_eq!(saved.base_url, "https://api.enterprise.example.com");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn workbuddy_browser_payload_keeps_its_deployment_and_millisecond_expiry() {
        let token = parse_workbuddy_credential(
            r#"{"code":0,"data":{"auth":{"accessToken":"a-1","refreshToken":"r-1","expiresAt":1900000000000,"domain":"www.workbuddy.ai"},"account":{"uid":"u-1"}}}"#,
            WORKBUDDY_CN_BACKEND,
            WORKBUDDY_CN_DOMAIN,
        )
        .expect("credential");
        assert_eq!(token.preset, "workbuddy");
        assert_eq!(token.access_token, "a-1");
        assert_eq!(token.refresh_token, "r-1");
        assert_eq!(token.expires_at, 1_900_000_000);
        assert_eq!(token.domain, "www.workbuddy.ai");
        assert_eq!(token.backend, "https://www.workbuddy.ai");
        assert_eq!(token.base_url, "https://www.workbuddy.ai/v2");
        assert_eq!(token.account_id, "u-1");
    }

    #[test]
    fn workbuddy_refresh_replaces_the_token_and_keeps_the_identity() {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-oauth-test-{}",
            random_token(6).unwrap()
        ));
        fs::create_dir_all(&dir).expect("dir");
        let token_file = dir.join("oauth.json");
        let (base, server) = serve_script(vec![response(
            r#"{"code":0,"data":{"accessToken":"new-access","refreshToken":"new-refresh","expiresIn":3600,"domain":"www.codebuddy.cn"}}"#,
        )]);
        fs::write(
            &token_file,
            format!(
                r#"{{"accessToken":"old-access","refreshToken":"old-refresh","expiresAt":1,"preset":"workbuddy","accountId":"u-1","domain":"www.codebuddy.cn","backend":"{base}","baseUrl":"{base}/v2"}}"#
            ),
        )
        .expect("seed");
        let mut cfg = config(&format!("{base}/unused"));
        cfg.oauth = OAuthConfig {
            preset: "workbuddy".to_string(),
            token_file: token_file.to_string_lossy().into_owned(),
            ..OAuthConfig::default()
        };
        let runtime = Runtime::from_config(&cfg).expect("runtime");
        assert_eq!(runtime.access_token().expect("refresh"), "new-access");
        let request = server.join().expect("server").remove(0);
        assert!(
            request.starts_with("POST /v2/plugin/auth/token/refresh"),
            "{request}"
        );
        assert!(
            request.contains("Authorization: Bearer old-access"),
            "{request}"
        );
        assert!(
            request.contains("x-refresh-token: old-refresh"),
            "{request}"
        );
        assert!(
            request.contains("x-auth-refresh-source: plugin"),
            "{request}"
        );
        let saved = runtime.load_token().expect("saved");
        assert_eq!(saved.access_token, "new-access");
        assert_eq!(saved.refresh_token, "new-refresh");
        assert_eq!(saved.account_id, "u-1");
        assert_eq!(saved.backend, base);
        assert_eq!(saved.domain, "www.codebuddy.cn");
        assert!(saved.expires_at > unix_now());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn manual_authorization_accepts_the_shapes_anthropic_shows() {
        assert_eq!(
            parse_manual_authorization("abc#xyz").expect("code#state"),
            ("abc".to_string(), "xyz".to_string())
        );
        assert_eq!(
            parse_manual_authorization(
                "https://platform.claude.com/oauth/code/callback?code=abc&state=xyz"
            )
            .expect("url"),
            ("abc".to_string(), "xyz".to_string())
        );
        assert_eq!(
            parse_manual_authorization("abc").expect("bare"),
            ("abc".to_string(), String::new())
        );
    }

    #[test]
    fn copilot_base_url_is_derived_from_proxy_ep() {
        assert_eq!(
            copilot_base_from_token("proxy.individual.githubcopilot.com"),
            "https://api.individual.githubcopilot.com"
        );
        assert_eq!(
            copilot_base_from_token(""),
            "https://api.individual.githubcopilot.com"
        );
    }

    #[test]
    fn anthropic_preset_exchanges_a_json_code_and_state() {
        let (base, server) = serve_script(vec![response(
            r#"{"access_token":"sk-ant-oat-1","refresh_token":"r-1","expires_in":3600}"#,
        )]);
        let mut cfg = config(&format!("{base}/token"));
        cfg.oauth = OAuthConfig {
            preset: "anthropic".to_string(),
            token_url: format!("{base}/token"),
            ..OAuthConfig::default()
        };
        let runtime = Runtime::from_config(&cfg).expect("runtime");
        let token = runtime
            .exchange_code(
                "code-1",
                "http://localhost:53692/callback",
                "verifier-1",
                "verifier-1",
            )
            .expect("code exchange");
        assert_eq!(token.access_token, "sk-ant-oat-1");
        assert_eq!(token.preset, "anthropic");
        let request = server.join().expect("server").remove(0);
        assert!(
            request.contains("Content-Type: application/json"),
            "{request}"
        );
        assert!(
            request.contains(r#""grant_type":"authorization_code""#),
            "{request}"
        );
        assert!(request.contains(r#""state":"verifier-1""#), "{request}");
        assert!(
            request.contains(r#""code_verifier":"verifier-1""#),
            "{request}"
        );
        assert!(
            request.contains("9d1c250a-e61b-44d9-88ed-5944d1962f5e"),
            "{request}"
        );
    }

    #[test]
    fn openrouter_preset_exchanges_a_code_for_a_permanent_key() {
        let (base, server) = serve_script(vec![response(r#"{"key":"sk-or-v1-permanent"}"#)]);
        let mut cfg = config(&format!("{base}/keys"));
        cfg.oauth = OAuthConfig {
            preset: "openrouter".to_string(),
            token_url: format!("{base}/keys"),
            ..OAuthConfig::default()
        };
        let runtime = Runtime::from_config(&cfg).expect("runtime");
        let token = runtime
            .exchange_code("code-1", "http://127.0.0.1:1/callback", "verifier-1", "")
            .expect("key exchange");
        assert_eq!(token.access_token, "sk-or-v1-permanent");
        assert_eq!(token.preset, "openrouter");
        assert_eq!(token.refresh_token, "");
        let request = server.join().expect("server").remove(0);
        assert!(
            request.contains(r#""code_challenge_method":"S256""#),
            "{request}"
        );
        assert!(
            request.contains(r#""code_verifier":"verifier-1""#),
            "{request}"
        );
    }

    #[test]
    fn api_key_login_uses_the_catalog_base_for_every_static_line() {
        for (preset, base) in [
            (
                "qianwen-token-plan",
                "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1",
            ),
            (
                "tencent-tokenhub",
                "https://tokenhub.tencentmaas.com/plan/v3",
            ),
            ("ollama", "https://ollama.com/v1"),
        ] {
            let mut cfg = Config::defaults();
            cfg.data_dir = std::env::temp_dir()
                .join(format!(
                    "agent-evolution-api-key-{}",
                    random_token(6).unwrap()
                ))
                .to_string_lossy()
                .into_owned();
            cfg.oauth = OAuthConfig {
                preset: preset.to_string(),
                ..OAuthConfig::default()
            };
            let runtime = Runtime::from_config(&cfg).expect("runtime");
            let mut out = Vec::new();
            let token = login_api_key_value(&runtime, "test-key", &mut out)
                .unwrap_or_else(|err| panic!("{preset}: {err}"));
            assert_eq!(token.preset, preset);
            assert_eq!(token.base_url, base);
            assert_eq!(token.access_token, "test-key");
            let _ = fs::remove_dir_all(&cfg.data_dir);
        }
    }

    #[test]
    fn api_key_login_refuses_a_browser_flow_line() {
        let mut cfg = Config::defaults();
        cfg.data_dir = std::env::temp_dir()
            .join(format!(
                "agent-evolution-api-key-{}",
                random_token(6).unwrap()
            ))
            .to_string_lossy()
            .into_owned();
        cfg.oauth = OAuthConfig {
            preset: "workbuddy".to_string(),
            region: "cn".to_string(),
            ..OAuthConfig::default()
        };
        let runtime = Runtime::from_config(&cfg).expect("runtime");
        let mut out = Vec::new();
        let err = login_api_key_value(&runtime, "test-key", &mut out)
            .expect_err("workbuddy is not an API-key line");
        assert!(err.contains("not an API-key line"), "{err}");
        let _ = fs::remove_dir_all(&cfg.data_dir);
    }

    #[test]
    fn refresh_uses_the_refresh_token_and_persists_rotation() {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-oauth-test-{}",
            random_token(6).unwrap()
        ));
        fs::create_dir_all(&dir).expect("dir");
        let token_file = dir.join("oauth.json");
        fs::write(
            &token_file,
            r#"{"accessToken":"old","refreshToken":"old-refresh","expiresAt":1}"#,
        )
        .expect("seed token");
        let (url, server) = serve_once(response(
            r#"{"access_token":"new-access","refresh_token":"new-refresh","expires_in":3600,"token_type":"Bearer"}"#,
        ));
        let mut cfg = config(&url);
        cfg.oauth.token_file = token_file.to_string_lossy().into_owned();
        let runtime = Runtime::from_config(&cfg).expect("runtime");
        assert_eq!(runtime.access_token().expect("token"), "new-access");
        let body = server.join().expect("server");
        assert!(body.contains("grant_type=refresh_token"), "{body}");
        assert!(body.contains("refresh_token=old-refresh"), "{body}");
        assert!(body.contains("client_id=client-1"), "{body}");
        let saved = runtime.load_token().expect("load token");
        assert_eq!(saved.refresh_token, "new-refresh");
        assert!(saved.expires_at > unix_now());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_expired_token_without_a_refresh_token_is_refused() {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-oauth-test-{}",
            random_token(6).unwrap()
        ));
        fs::create_dir_all(&dir).expect("dir");
        let token_file = dir.join("oauth.json");
        fs::write(&token_file, r#"{"accessToken":"old","expiresAt":1}"#).expect("seed");
        let mut cfg = config("http://127.0.0.1:9/token");
        cfg.oauth.token_file = token_file.to_string_lossy().into_owned();
        let err = Runtime::from_config(&cfg)
            .expect("runtime")
            .access_token()
            .expect_err("must refuse");
        assert!(err.contains("no refresh token"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_token_from_another_preset_is_not_sent() {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-oauth-test-{}",
            random_token(6).unwrap()
        ));
        fs::create_dir_all(&dir).expect("dir");
        let token_file = dir.join("oauth.json");
        fs::write(
            &token_file,
            r#"{"accessToken":"one-line-secret","preset":"openai-codex"}"#,
        )
        .expect("seed");
        let mut cfg = config("http://127.0.0.1:9/token");
        cfg.oauth.preset = "anthropic".to_string();
        cfg.oauth.token_file = token_file.to_string_lossy().into_owned();
        let err = Runtime::from_config(&cfg)
            .expect("runtime")
            .access_token()
            .expect_err("must refuse a foreign token");
        assert!(err.contains("belongs to"), "{err}");
        assert!(!err.contains("one-line-secret"), "{err}");

        fs::write(
            &token_file,
            r#"{"accessToken":"right-line","preset":"anthropic"}"#,
        )
        .expect("seed");
        assert_eq!(
            Runtime::from_config(&cfg)
                .expect("runtime")
                .access_token()
                .expect("matching token"),
            "right-line"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_a_token_leaves_no_temporary_file_behind() {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-oauth-test-{}",
            random_token(6).unwrap()
        ));
        fs::create_dir_all(&dir).expect("dir");
        let mut cfg = config("http://127.0.0.1:9/token");
        cfg.data_dir = dir.to_string_lossy().into_owned();
        cfg.oauth = OAuthConfig {
            preset: "anthropic".to_string(),
            ..OAuthConfig::default()
        };
        save_token_for(
            &cfg,
            &StoredToken {
                access_token: "atomic".into(),
                preset: "anthropic".into(),
                ..StoredToken::default()
            },
        )
        .expect("save token");
        let saved = dir.join("oauth").join("anthropic.json");
        assert!(saved.is_file());
        let leftovers = fs::read_dir(saved.parent().expect("oauth dir"))
            .expect("read oauth dir")
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(leftovers, 0, "an atomic token write left a temp file");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn each_built_in_line_writes_its_own_token_file() {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-oauth-test-{}",
            random_token(6).unwrap()
        ));
        fs::create_dir_all(&dir).expect("dir");
        let mut cfg = config("http://127.0.0.1:9/token");
        cfg.data_dir = dir.to_string_lossy().into_owned();
        cfg.oauth = OAuthConfig {
            preset: "anthropic".to_string(),
            ..OAuthConfig::default()
        };
        let runtime = Runtime::from_config(&cfg).expect("runtime");
        assert_eq!(
            runtime.token_file(),
            dir.join("oauth").join("anthropic.json")
        );
        save_token_for(
            &cfg,
            &StoredToken {
                access_token: "anthropic-token".into(),
                preset: "anthropic".into(),
                ..StoredToken::default()
            },
        )
        .expect("save anthropic token");
        assert!(dir.join("oauth").join("anthropic.json").is_file());

        let mut other = cfg.clone();
        other.oauth.preset = "openai-codex".to_string();
        let other_runtime = Runtime::from_config(&other).expect("runtime");
        assert_ne!(
            other_runtime.token_file(),
            dir.join("oauth").join("anthropic.json")
        );
        let err = other_runtime
            .access_token()
            .expect_err("the other line has no token");
        assert!(err.contains("not logged in"), "{err}");
        assert_eq!(
            Runtime::from_config(&cfg)
                .expect("runtime")
                .access_token()
                .expect("anthropic token survives"),
            "anthropic-token"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn named_accounts_get_their_own_files_and_are_discovered_without_secrets() {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-oauth-test-{}",
            random_token(6).unwrap()
        ));
        fs::create_dir_all(&dir).expect("dir");
        let mut cfg = config("http://127.0.0.1:9/token");
        cfg.data_dir = dir.to_string_lossy().into_owned();
        cfg.oauth = OAuthConfig {
            preset: "anthropic".to_string(),
            ..OAuthConfig::default()
        };
        save_token_for(
            &cfg,
            &StoredToken {
                access_token: "default-secret".into(),
                preset: "anthropic".into(),
                ..StoredToken::default()
            },
        )
        .expect("save default");
        let mut work = cfg.clone();
        work.oauth.account = "work".into();
        save_token_for(
            &work,
            &StoredToken {
                access_token: "work-secret".into(),
                preset: "anthropic".into(),
                account_id: "acct-work".into(),
                ..StoredToken::default()
            },
        )
        .expect("save work");

        assert!(dir.join("oauth").join("anthropic.json").is_file());
        assert!(dir.join("oauth").join("anthropic.work.json").is_file());
        let work_runtime = Runtime::from_config(&work).expect("work runtime");
        assert_eq!(
            work_runtime.token_file(),
            dir.join("oauth").join("anthropic.work.json")
        );
        assert_eq!(
            work_runtime.access_token().expect("work token"),
            "work-secret"
        );
        let default_runtime = Runtime::from_config(&cfg).expect("default runtime");
        assert_eq!(
            default_runtime.access_token().expect("default token"),
            "default-secret"
        );

        let accounts = accounts_for_line(&cfg, "anthropic");
        assert_eq!(
            accounts
                .iter()
                .map(|account| account.id.as_str())
                .collect::<Vec<_>>(),
            vec!["", "work"]
        );
        assert_eq!(accounts[0].label, "默认");
        assert_eq!(accounts[1].label, "work");
        assert!(accounts
            .iter()
            .all(|account| !account.label.contains("secret")));

        let mut explicit = cfg.clone();
        explicit.oauth.token_file = dir.join("one.json").to_string_lossy().into_owned();
        assert!(
            accounts_for_line(&explicit, "anthropic").is_empty(),
            "an explicit single file disables account separation"
        );

        // A named file is only usable when its recorded preset is this line.
        let mut foreign = cfg.clone();
        foreign.oauth.account = "foreign".into();
        save_token_for(
            &foreign,
            &StoredToken {
                access_token: "foreign-secret".into(),
                preset: "openai-codex".into(),
                ..StoredToken::default()
            },
        )
        .expect("save foreign");
        assert!(Runtime::from_config(&foreign)
            .expect("foreign runtime")
            .access_token()
            .expect_err("foreign token must be refused")
            .contains("belongs to"));
        assert_eq!(
            accounts_for_line(&cfg, "anthropic")
                .into_iter()
                .map(|account| account.id)
                .collect::<Vec<_>>(),
            vec!["", "work"],
            "a foreign named file is not listed"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_named_account_never_falls_back_to_the_legacy_default_file() {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-oauth-test-{}",
            random_token(6).unwrap()
        ));
        fs::create_dir_all(&dir).expect("dir");
        fs::write(
            dir.join("oauth.json"),
            r#"{"accessToken":"legacy-secret","preset":"anthropic"}"#,
        )
        .expect("seed legacy");
        let mut cfg = config("http://127.0.0.1:9/token");
        cfg.data_dir = dir.to_string_lossy().into_owned();
        cfg.oauth = OAuthConfig {
            preset: "anthropic".to_string(),
            account: "work".to_string(),
            ..OAuthConfig::default()
        };
        let runtime = Runtime::from_config(&cfg).expect("runtime");
        assert_eq!(
            runtime.token_file(),
            dir.join("oauth").join("anthropic.work.json")
        );
        let err = runtime.access_token().expect_err("no fallback for named");
        assert!(err.contains("not logged in"), "{err}");
        assert!(!err.contains("legacy-secret"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_legacy_single_file_is_read_only_for_its_own_preset() {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-oauth-test-{}",
            random_token(6).unwrap()
        ));
        fs::create_dir_all(&dir).expect("dir");
        let legacy = dir.join("oauth.json");
        fs::write(
            &legacy,
            r#"{"accessToken":"legacy-anthropic","preset":"anthropic"}"#,
        )
        .expect("seed legacy token");

        let mut anthropic = config("http://127.0.0.1:9/token");
        anthropic.data_dir = dir.to_string_lossy().into_owned();
        anthropic.oauth = OAuthConfig {
            preset: "anthropic".to_string(),
            ..OAuthConfig::default()
        };
        let anthropic_runtime = Runtime::from_config(&anthropic).expect("runtime");
        assert_eq!(anthropic_runtime.token_file(), legacy);
        assert_eq!(
            anthropic_runtime.access_token().expect("legacy token"),
            "legacy-anthropic"
        );

        let mut codex = anthropic.clone();
        codex.oauth.preset = "openai-codex".to_string();
        let codex_runtime = Runtime::from_config(&codex).expect("runtime");
        assert!(codex_runtime
            .access_token()
            .expect_err("a foreign legacy token is not this line's")
            .contains("not logged in"));
        assert_eq!(
            stored_preset(&codex).expect("read token preset"),
            None,
            "the legacy file must not claim the other line"
        );

        save_token_for(
            &codex,
            &StoredToken {
                access_token: "codex-token".into(),
                preset: "openai-codex".into(),
                ..StoredToken::default()
            },
        )
        .expect("save codex token");
        assert_eq!(
            Runtime::from_config(&anthropic)
                .expect("runtime")
                .access_token()
                .expect("legacy anthropic still works"),
            "legacy-anthropic"
        );
        assert_eq!(
            Runtime::from_config(&codex)
                .expect("runtime")
                .access_token()
                .expect("codex token"),
            "codex-token"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_explicit_token_file_does_not_fall_back_to_the_legacy_file() {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-oauth-test-{}",
            random_token(6).unwrap()
        ));
        fs::create_dir_all(&dir).expect("dir");
        let legacy = dir.join("oauth.json");
        fs::write(
            &legacy,
            r#"{"accessToken":"legacy-anthropic","preset":"anthropic"}"#,
        )
        .expect("seed legacy token");

        let explicit = dir.join("explicit.json");
        let mut cfg = config("http://127.0.0.1:9/token");
        cfg.data_dir = dir.to_string_lossy().into_owned();
        cfg.oauth = OAuthConfig {
            preset: "anthropic".to_string(),
            token_file: explicit.to_string_lossy().into_owned(),
            ..OAuthConfig::default()
        };
        let runtime = Runtime::from_config(&cfg).expect("runtime");
        assert_eq!(runtime.token_file(), explicit);
        assert!(
            runtime
                .access_token()
                .expect_err("an explicit path must not borrow a legacy token")
                .contains("not logged in"),
            "the error must name the missing explicit file"
        );

        fs::write(
            &explicit,
            r#"{"accessToken":"explicit-anthropic","preset":"anthropic"}"#,
        )
        .expect("seed explicit token");
        assert_eq!(
            Runtime::from_config(&cfg)
                .expect("runtime")
                .access_token()
                .expect("explicit token"),
            "explicit-anthropic"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn logout_removes_only_this_lines_legacy_token() {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-oauth-test-{}",
            random_token(6).unwrap()
        ));
        fs::create_dir_all(&dir).expect("dir");
        let legacy = dir.join("oauth.json");
        fs::write(
            &legacy,
            r#"{"accessToken":"other-line","preset":"openai-codex"}"#,
        )
        .expect("seed legacy token");
        let mut cfg = config("http://127.0.0.1:9/token");
        cfg.data_dir = dir.to_string_lossy().into_owned();
        cfg.oauth = OAuthConfig {
            preset: "anthropic".to_string(),
            ..OAuthConfig::default()
        };
        let runtime = Runtime::from_config(&cfg).expect("runtime");
        assert_eq!(runtime.remove_tokens().expect("remove"), 0);
        assert!(legacy.is_file(), "a foreign legacy file must survive");

        fs::write(
            &legacy,
            r#"{"accessToken":"anthropic","preset":"anthropic"}"#,
        )
        .expect("seed own legacy token");
        let runtime = Runtime::from_config(&cfg).expect("runtime");
        assert_eq!(runtime.remove_tokens().expect("remove"), 1);
        assert!(!legacy.exists(), "this line's legacy file is removed");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrent_callers_refresh_once() {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-oauth-test-{}",
            random_token(6).unwrap()
        ));
        fs::create_dir_all(&dir).expect("dir");
        let token_file = dir.join("oauth.json");
        fs::write(
            &token_file,
            r#"{"accessToken":"old","refreshToken":"old-refresh","expiresAt":1}"#,
        )
        .expect("seed token");
        let (url, server) = serve_once(response(
            r#"{"access_token":"new-access","refresh_token":"new-refresh","expires_in":3600}"#,
        ));
        let mut cfg = config(&url);
        cfg.oauth.token_file = token_file.to_string_lossy().into_owned();
        let runtime = Arc::new(Runtime::from_config(&cfg).expect("runtime"));
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let runtime = Arc::clone(&runtime);
                std::thread::spawn(move || runtime.access_token())
            })
            .collect();
        for thread in threads {
            assert_eq!(thread.join().expect("thread").expect("token"), "new-access");
        }
        let body = server.join().expect("server");
        assert!(body.contains("grant_type=refresh_token"), "{body}");
        let saved = runtime.load_token().expect("load token");
        assert_eq!(saved.access_token, "new-access");
        assert_eq!(saved.refresh_token, "new-refresh");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pkce_challenge_is_base64url_of_sha256() {
        // RFC 7636 Appendix B.
        assert_eq!(
            base64url(&agent_evolution_core::sha256_bytes(
                b"dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"
            )),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert!(!base64url(b"any carnal pleasure.").contains('='));
    }

    #[test]
    fn redirect_must_be_a_loopback_url_with_an_explicit_port() {
        let parsed = Redirect::parse("http://127.0.0.1:0/callback").expect("parse");
        assert_eq!(parsed.port, 0);
        assert_eq!(parsed.path, "/callback");
        assert!(Redirect::parse("http://example.com:8080/callback").is_err());
        assert!(Redirect::parse("http://127.0.0.1/callback").is_err());
    }

    #[test]
    fn callback_code_is_returned_only_for_the_expected_state() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let addr = listener.local_addr().expect("addr");
        let client = std::thread::spawn(move || {
            let mut stream = TcpStream::connect(addr).expect("connect");
            stream
                .write_all(
                    b"GET /callback?code=the-code&state=the-state HTTP/1.1\r\nHost: x\r\n\r\n",
                )
                .expect("write");
            let mut reply = String::new();
            let _ = stream.read_to_string(&mut reply);
            reply
        });
        let code = wait_for_code(&listener, "/callback", "the-state").expect("code");
        assert_eq!(code, "the-code");
        assert!(client.join().expect("client").starts_with("HTTP/1.1 200"));
    }
}
