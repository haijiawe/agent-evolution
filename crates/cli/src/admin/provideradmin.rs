//! The write half of the provider panel.
//!
//! This module owns the two files a provider switch touches: `config.json` and
//! the OAuth token file. It is deliberately in `agent-evolution-cli`; `agent-evolution-server`
//! only sees the [`agent_evolution_server::providers_route::Admin`] trait.
//!
//! The rule that shapes every method here: a token belongs to the line named in
//! its `preset`. A switch refuses to point a new provider at a token file that
//! says something else. The UI can then ask for a key or a browser login instead
//! of sending one provider's bearer to another host.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use agent_evolution_config::subscription::{self, SubscriptionLine};
use agent_evolution_config::{Config, ModelDefaultConfig};
use agent_evolution_server::providers_route::{
    Admin, AdminError, CatalogModel, CatalogReply, CatalogRequest, CurrentModelReply,
    DefaultsReply, DefaultsRequest, EffortReply, EffortRequest, KeyRequest, ModelDefaults,
    ModelSwitchReply, Mutation, OAuthRequest, OAuthStart, OAuthStatus, ProbeReply, ProbeRequest,
    SelectRequest,
};
#[cfg(test)]
use serde_json::json;
use serde_json::Value;

/// OAuth fields whose value belonged to the *old* preset. Keeping any of them
/// while changing `preset` would let a stale client id or endpoint win over the
/// new preset's defaults, so a built-in switch removes them. `tokenFile` and
/// `region` are deliberately kept: the first is the operator's chosen location,
/// the second is deployment state.
const PRESET_FIELDS: &[&str] = &[
    "deviceAuthorizationUrl",
    "deviceTokenUrl",
    "deviceVerificationUrl",
    "authorizeUrl",
    "tokenUrl",
    "copilotTokenUrl",
    "clientId",
    "clientSecret",
    "scope",
    "audience",
    "tokenStyle",
    "redirectUri",
];

pub struct ProviderAdmin {
    inner: Arc<Inner>,
}

#[derive(Clone, PartialEq, Eq)]
struct StartLine {
    provider: String,
    preset: String,
    account: String,
    base_url: String,
}

impl StartLine {
    fn capture(cfg: &Config) -> Self {
        Self {
            provider: cfg.provider.trim().to_string(),
            preset: cfg.oauth.preset_name(),
            account: cfg.oauth.account.trim().to_string(),
            base_url: cfg.base_url.trim().to_string(),
        }
    }

    /// True when the operator changed none of the fields a login would replace.
    /// A model edit is irrelevant; a provider, preset, account or gateway edit
    /// is not.
    fn unchanged(&self, cfg: &Config) -> bool {
        self.provider == cfg.provider.trim()
            && self.preset == cfg.oauth.preset_name()
            && self.account == cfg.oauth.account.trim()
            && self.base_url == cfg.base_url.trim()
    }
}

struct Inner {
    path: PathBuf,
    cfg: Mutex<Config>,
    /// The model every live `WebRunner` reads when it rebuilds a resident host.
    /// Shared with the web layer; a change here must bump `model_epoch` so the
    /// next turn drops hosts built against the previous model.
    runtime_model: Arc<Mutex<String>>,
    model_epoch: Arc<AtomicU64>,
    /// The reasoning level this process asks for, independent of the file. The
    /// web runner reads it when it rebuilds a host, so a change reaches the
    /// next turn without a restart. Empty means "whatever `config.json` says".
    runtime_effort: Arc<Mutex<String>>,
    /// Serialises the read-patch-validate-rename cycle. The config lock alone is
    /// not enough: `set_key` may drop it while a token is written, and two
    /// writers would otherwise share one temporary file.
    write_lock: Mutex<()>,
    jobs: Mutex<HashMap<String, Arc<Mutex<OAuthStatus>>>>,
    next: AtomicU64,
}

impl Inner {
    /// Write `config.json` while the caller already holds the config guard.
    /// Holding the guard across the token operation and this write is what
    /// prevents two admin calls from interleaving a token for one line with a
    /// config for another. The write lock serialises the file cycle itself.
    fn patch_locked(
        &self,
        cfg: &mut Config,
        provider: &str,
        model: &str,
        account: &str,
    ) -> Result<Config, String> {
        let _write = self
            .write_lock
            .lock()
            .map_err(|_| "the provider write lock is poisoned".to_string())?;
        let next = write_config(&self.path, provider, model, provider, account)?;
        *cfg = next.clone();
        Ok(next)
    }

    /// Apply a completed browser login only if the operator has not switched
    /// away. The config guard is held from the check through the token write
    /// and the rename, so a concurrent select cannot slip between them.
    fn finish_oauth(
        &self,
        line: &SubscriptionLine,
        token: &crate::oauth::StoredToken,
        start: &StartLine,
    ) -> Result<(), String> {
        let mut cfg = self
            .cfg
            .lock()
            .map_err(|_| "the provider config lock is poisoned".to_string())?;
        // `unchanged` includes account and baseUrl. Comparing only the provider
        // or preset let a same-line account/gateway edit be silently undone by
        // a login that started before that edit.
        if !start.unchanged(&cfg) {
            return Err(format!(
                "登录完成，但当前线路已切换；{} 的凭据未写入，请切回后重新登录",
                line.label
            ));
        }
        let target_cfg = ProviderAdmin::line_config(&cfg, line, &start.account);
        crate::oauth::save_token_for(&target_cfg, token)?;
        self.patch_locked(&mut cfg, line.id, "", &start.account)
            .map_err(|err| format!("token 已保存，但 config.json 未更新：{err}"))?;
        Ok(())
    }
}

impl ProviderAdmin {
    pub fn new(path: PathBuf, cfg: Config) -> Self {
        let model = cfg.model.trim().to_string();
        Self::with_runtime_model(
            path,
            cfg,
            Arc::new(Mutex::new(model)),
            Arc::new(AtomicU64::new(0)),
        )
    }

    /// Build an admin whose writes also move the running web runner's model.
    /// Tests and one-shot CLI calls use [`Self::new`], which keeps a private
    /// state no runner observes.
    pub fn with_runtime_model(
        path: PathBuf,
        cfg: Config,
        runtime_model: Arc<Mutex<String>>,
        model_epoch: Arc<AtomicU64>,
    ) -> Self {
        Self::with_runtime_state(
            path,
            cfg,
            runtime_model,
            model_epoch,
            Arc::new(Mutex::new(String::new())),
        )
    }

    /// Same, plus the reasoning level the runner asks for. The two sides hold
    /// the same `Arc`, so a chip in the composer and a write in settings move
    /// the same value without a restart.
    pub fn with_runtime_state(
        path: PathBuf,
        cfg: Config,
        runtime_model: Arc<Mutex<String>>,
        model_epoch: Arc<AtomicU64>,
        runtime_effort: Arc<Mutex<String>>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                path,
                cfg: Mutex::new(cfg),
                runtime_model,
                model_epoch,
                runtime_effort,
                write_lock: Mutex::new(()),
                jobs: Mutex::new(HashMap::new()),
                next: AtomicU64::new(1),
            }),
        }
    }

    fn lock_config(&self) -> Result<std::sync::MutexGuard<'_, Config>, AdminError> {
        self.inner
            .cfg
            .lock()
            .map_err(|_| AdminError::internal("the provider config lock is poisoned"))
    }

    /// A copy that asks the credential helpers about `line`, without changing
    /// the file. `baseUrl` is cleared because a built-in line's endpoint belongs
    /// to the catalogue; carrying a gateway from the old line would point the
    /// new provider at the wrong host.
    fn line_config(cfg: &Config, line: &SubscriptionLine, account: &str) -> Config {
        let mut next = cfg.clone();
        next.provider = line.id.to_string();
        next.base_url.clear();
        next.oauth.preset = line.id.to_string();
        next.oauth.account = account.trim().to_string();
        next
    }

    /// Validate the account name before it can become a file path. A named
    /// account and an explicit `oauth.tokenFile` cannot coexist: the explicit
    /// file is intentionally a single shared override.
    fn account(cfg: &Config, value: &str) -> Result<String, AdminError> {
        let account = value.trim().to_string();
        if account.is_empty() {
            return Ok(account);
        }
        if !cfg.oauth.token_file.trim().is_empty() {
            return Err(AdminError::bad(
                "oauth.tokenFile 未启用分账号；请先清空 tokenFile 再使用账号名",
            ));
        }
        if !agent_evolution_config::valid_account_name(&account) {
            return Err(AdminError::bad(
                "账号名只能是 1..=32 位 ASCII 字母、数字、'_' 或 '-'",
            ));
        }
        Ok(account)
    }

    fn mutation(&self, line: &SubscriptionLine, account: &str, cfg: &Config) -> Mutation {
        Mutation {
            provider: line.id.to_string(),
            account: account.to_string(),
            label: line.label.to_string(),
            model: cfg.model.clone(),
            restart_required: true,
            message: "已写入 config.json；重启 agent-evolution web 后才会使用新线路。".to_string(),
        }
    }
}

impl Admin for ProviderAdmin {
    fn select(&self, request: SelectRequest) -> Result<Mutation, AdminError> {
        let target = subscription::find(&request.provider).ok_or_else(|| {
            AdminError::bad(format!("unknown provider line: {}", request.provider))
        })?;
        let mut cfg = self.lock_config()?;
        let account = Self::account(&cfg, &request.account)?;
        let target_cfg = Self::line_config(&cfg, target, &account);

        let Some(preset) = crate::oauth::stored_preset(&target_cfg)
            .map_err(|err| AdminError::internal(format!("read token file: {err}")))?
        else {
            return Err(AdminError::conflict(format!(
                "{} 的{}还没有凭据：API-key 线路请先写 key，OAuth 线路请先登录",
                target.label,
                if account.is_empty() {
                    "默认账号".to_string()
                } else {
                    format!("账号 {account} ")
                }
            )));
        };
        if subscription::canonical_alias(&preset.to_ascii_lowercase())
            != subscription::canonical_alias(target.id)
        {
            return Err(AdminError::conflict(format!(
                "{} 的 token 文件属于 {}；切换前请先为这条线路登录或写 key",
                target.label, preset
            )));
        }

        let model = request.model.trim();
        let next = self
            .inner
            .patch_locked(&mut cfg, target.id, model, &account)
            .map_err(AdminError::internal)?;
        let mutation = self.mutation(target, &account, &next);
        Ok(mutation)
    }

    fn set_key(&self, request: KeyRequest) -> Result<Mutation, AdminError> {
        let target = subscription::find(&request.provider).ok_or_else(|| {
            AdminError::bad(format!("unknown provider line: {}", request.provider))
        })?;
        if !target.is_api_key() {
            return Err(AdminError::conflict(format!(
                "{} 使用浏览器登录，不接收 API key",
                target.label
            )));
        }
        let key = request.key.trim();
        if key.is_empty() {
            return Err(AdminError::bad("API key 不能为空"));
        }
        if key.len() > 16_384 {
            return Err(AdminError::bad("API key 过长"));
        }
        if key.chars().any(|c| c.is_control()) {
            return Err(AdminError::bad("API key 不能包含控制字符"));
        }

        let mut cfg = self.lock_config()?;
        let account = Self::account(&cfg, &request.account)?;
        let target_cfg = Self::line_config(&cfg, target, &account);
        crate::oauth::save_api_key(&target_cfg, target.id, key)
            .map_err(|err| AdminError::internal(format!("store API key: {err}")))?;

        let model = request.model.trim();
        let next = match self
            .inner
            .patch_locked(&mut cfg, target.id, model, &account)
        {
            Ok(next) => next,
            Err(err) => {
                return Err(AdminError::internal(format!(
                    "key 已写入，但 config.json 未更新：{err}"
                )))
            }
        };
        Ok(self.mutation(target, &account, &next))
    }

    fn begin_oauth(&self, request: OAuthRequest) -> Result<OAuthStart, AdminError> {
        let target = subscription::find(&request.provider).ok_or_else(|| {
            AdminError::bad(format!("unknown provider line: {}", request.provider))
        })?;
        if target.is_api_key() {
            return Err(AdminError::conflict(format!(
                "{} 使用 API key，不启动浏览器登录",
                target.label
            )));
        }

        let cfg = self.lock_config()?;
        let account = Self::account(&cfg, &request.account)?;
        let start = StartLine::capture(&cfg);
        let target_cfg = Self::line_config(&cfg, target, &account);
        drop(cfg);
        let id = format!(
            "{}-{}",
            std::process::id(),
            self.inner.next.fetch_add(1, Ordering::Relaxed)
        );
        let status = Arc::new(Mutex::new(OAuthStatus {
            id: id.clone(),
            provider: target.id.to_string(),
            account: account.clone(),
            state: "starting".to_string(),
            url: String::new(),
            code: String::new(),
            message: "正在启动浏览器登录".to_string(),
        }));
        {
            let mut jobs = self
                .inner
                .jobs
                .lock()
                .map_err(|_| AdminError::internal("the login job lock is poisoned"))?;
            if jobs.values().any(|job| {
                job.lock()
                    .map(|state| {
                        state.provider == target.id
                            && state.account == account
                            && state.state != "done"
                            && state.state != "failed"
                    })
                    .unwrap_or(false)
            }) {
                return Err(AdminError::conflict(format!(
                    "{} 的{}已有一个登录在进行中",
                    target.label,
                    if account.is_empty() {
                        "默认账号".to_string()
                    } else {
                        format!("账号 {account} ")
                    }
                )));
            }
            jobs.insert(id.clone(), Arc::clone(&status));
        }

        let inner = Arc::clone(&self.inner);
        let provider = target.id.to_string();
        let target_line = *target;
        std::thread::spawn(move || {
            let mut sink = LineSink {
                pending: Vec::new(),
                status: Arc::clone(&status),
                provider: provider.clone(),
            };
            let result = crate::oauth::login_oauth(&target_cfg, &mut sink);
            let (state, message) = match result {
                Ok(token) => match inner.finish_oauth(&target_line, &token, &start) {
                    Ok(()) => (
                        "done",
                        "已登录并写入 config.json；重启 agent-evolution web 后生效。".to_string(),
                    ),
                    Err(err) => ("failed", err),
                },
                Err(message) => ("failed", message),
            };
            if let Ok(mut current) = status.lock() {
                current.state = state.to_string();
                current.message = message;
            }
        });

        Ok(OAuthStart {
            id,
            provider: target.id.to_string(),
            account,
            state: "starting".to_string(),
        })
    }

    fn oauth_status(&self, id: &str) -> Result<OAuthStatus, AdminError> {
        let jobs = self
            .inner
            .jobs
            .lock()
            .map_err(|_| AdminError::internal("the login job lock is poisoned"))?;
        let job = jobs
            .get(id)
            .ok_or_else(|| AdminError::not_found("no such browser login"))?;
        job.lock()
            .map(|status| status.clone())
            .map_err(|_| AdminError::internal("the login status lock is poisoned"))
    }

    fn probe(&self, request: ProbeRequest) -> Result<ProbeReply, AdminError> {
        let cfg = self.lock_config()?.clone();
        let current = subscription::canonical_alias(cfg.provider.trim()).to_string();
        let requested = request.provider.trim();
        let provider = if requested.is_empty() {
            current.clone()
        } else {
            subscription::canonical_alias(&requested.to_ascii_lowercase()).to_string()
        };
        let line =
            if provider == current {
                None
            } else {
                Some(subscription::find(&provider).ok_or_else(|| {
                    AdminError::bad(format!("unknown provider line: {requested}"))
                })?)
            };
        let account = if request.account.trim().is_empty() {
            if line.is_none() {
                cfg.oauth.account.trim().to_string()
            } else {
                String::new()
            }
        } else {
            Self::account(&cfg, &request.account)?
        };
        let model = if request.model.trim().is_empty() {
            cfg.model.trim().to_string()
        } else {
            request.model.trim().to_string()
        };
        if model.is_empty() {
            return Err(AdminError::bad("no model configured for this probe"));
        }
        let mut target = match line {
            Some(line) => Self::line_config(&cfg, line, &account),
            None => cfg.clone(),
        };
        target.provider = provider.clone();
        target.model = model.clone();
        target.oauth.account = account.clone();
        // A probe asks one line, not the operator's fallback chain: a healthy
        // backup answering while the named line is down would be a false pass.
        target.fallback.clear();

        let started = std::time::Instant::now();
        let reply = match crate::build_provider(&target) {
            Ok((client, _label)) => {
                let request = agent_evolution_llm::Request {
                    model: model.clone(),
                    messages: vec![agent_evolution_llm::Message::user("Reply with OK.")],
                    max_tokens: Some(1),
                    ..agent_evolution_llm::Request::default()
                };
                match client.stream(&request) {
                    Ok(_) => ProbeReply {
                        ok: true,
                        provider,
                        account,
                        model,
                        status: 200,
                        latency_ms: elapsed_ms(started),
                        message: "线路已响应".to_string(),
                    },
                    Err(error) => probe_failure(error, provider, account, model, started),
                }
            }
            Err(error) => ProbeReply {
                ok: false,
                provider,
                account,
                model,
                status: 0,
                latency_ms: elapsed_ms(started),
                message: format!("线路无法构建：{}", first_line(error.message())),
            },
        };
        Ok(reply)
    }

    fn catalog(&self, request: CatalogRequest) -> Result<CatalogReply, AdminError> {
        let cfg = self.lock_config()?.clone();
        let current = subscription::canonical_alias(cfg.provider.trim()).to_string();
        let requested = request.provider.trim();
        let provider = if requested.is_empty() {
            current.clone()
        } else {
            subscription::canonical_alias(&requested.to_ascii_lowercase()).to_string()
        };
        let line =
            if provider == current {
                None
            } else {
                Some(subscription::find(&provider).ok_or_else(|| {
                    AdminError::bad(format!("unknown provider line: {requested}"))
                })?)
            };
        let account = if request.account.trim().is_empty() {
            if line.is_none() {
                cfg.oauth.account.trim().to_string()
            } else {
                String::new()
            }
        } else {
            Self::account(&cfg, &request.account)?
        };
        let mut target = match line {
            Some(line) => Self::line_config(&cfg, line, &account),
            None => cfg.clone(),
        };
        target.provider = provider.clone();
        target.oauth.account = account.clone();
        // A catalogue belongs to one line. Asking the fallback chain would let
        // a healthy backup answer while the named line is down.
        target.fallback.clear();

        let started = std::time::Instant::now();
        let client = match agent_evolution_llm::Client::new(crate::llm_options(&target)) {
            Ok(client) => client,
            Err(error) => return Ok(catalog_failure(provider, account, started, error)),
        };
        let configured = target.model.trim().to_string();
        let models = match client.list_models() {
            Ok(models) => models,
            Err(error) => return Ok(catalog_failure(provider, account, started, error)),
        };
        let mut rows: Vec<CatalogModel> = models
            .into_iter()
            .map(|model| CatalogModel {
                configured: !configured.is_empty() && model.id == configured,
                id: model.id,
                name: model.name,
                context_window_tokens: model.context_window,
                max_output_tokens: model.max_output_tokens,
                reasoning: model.reasoning,
                reasoning_efforts: model.reasoning_efforts,
                capabilities: model.capabilities,
            })
            .collect();
        rows.sort_by(|left, right| {
            right.configured.cmp(&left.configured).then_with(|| {
                left.id
                    .to_ascii_lowercase()
                    .cmp(&right.id.to_ascii_lowercase())
            })
        });
        let truncated = rows.len() >= 500;
        let count = rows.len();
        Ok(CatalogReply {
            ok: true,
            provider,
            account,
            status: 200,
            latency_ms: elapsed_ms(started),
            models: rows,
            truncated,
            message: if count == 0 {
                "上游返回了 0 个模型".to_string()
            } else {
                format!("已从上游获取 {count} 个模型")
            },
        })
    }

    fn write_defaults(&self, request: DefaultsRequest) -> Result<DefaultsReply, AdminError> {
        let mut cfg = self.lock_config()?;
        let current_provider = subscription::canonical_alias(cfg.provider.trim()).to_string();
        let requested_provider = request.provider.trim();
        if !requested_provider.is_empty()
            && !current_provider.is_empty()
            && subscription::canonical_alias(&requested_provider.to_ascii_lowercase())
                != current_provider
        {
            return Err(AdminError::bad(format!(
                "生成默认值只能写给当前线路，而不是 {requested_provider}"
            )));
        }
        let model = if request.model.trim().is_empty() {
            cfg.model.trim().to_string()
        } else {
            request.model.trim().to_string()
        };
        if model.is_empty() {
            return Err(AdminError::bad(
                "还没有模型：先选择或填写一个模型，再保存生成默认值",
            ));
        }
        let effort = request.reasoning_effort.trim().to_string();
        if !effort.is_empty() {
            let api = crate::llm_options(&cfg).api;
            if !matches!(
                api,
                Some(
                    agent_evolution_llm::Api::OpenAi
                        | agent_evolution_llm::Api::Responses
                        | agent_evolution_llm::Api::Codex
                )
            ) {
                return Err(AdminError::bad(
                    "思考强度只对 OpenAI/Responses 协议生效；当前线路没有这个字段",
                ));
            }
        }
        let row = ModelDefaultConfig {
            model: model.clone(),
            temperature: request.temperature,
            top_p: request.top_p,
            max_output_tokens: request.max_output_tokens,
            reasoning_effort: effort,
        };
        let mut candidate = cfg.clone();
        candidate.set_model_default(row.clone());
        candidate.validate().map_err(|error| {
            AdminError::bad(format!("生成默认值未通过校验：{}", error.message()))
        })?;

        // Hold the same cross-process config lock the other writes use, then
        // commit through a temp file so a crash cannot leave half a document.
        let _write = self
            .inner
            .write_lock
            .lock()
            .map_err(|_| AdminError::internal("the provider write lock is poisoned"))?;
        let saved = write_model_defaults(&self.inner.path, &row)
            .map_err(|message| AdminError::internal(format!("保存生成默认值失败：{message}")))?;
        *cfg = saved;

        let defaults = ModelDefaults {
            temperature: row.temperature,
            top_p: row.top_p,
            max_output_tokens: row.max_output_tokens,
            reasoning_effort: row.reasoning_effort.clone(),
        };
        // Only the model the process is asking for decides the live level; a
        // row written for another model must not change this turn's request.
        let live_model = self
            .inner
            .runtime_model
            .lock()
            .map(|live| live.clone())
            .unwrap_or_default();
        if live_model.trim() == model {
            if let Ok(mut live) = self.inner.runtime_effort.lock() {
                *live = row.reasoning_effort.trim().to_string();
            }
        }
        self.inner.model_epoch.fetch_add(1, Ordering::SeqCst);
        let cleared = row.is_empty();
        Ok(DefaultsReply {
            provider: current_provider,
            model,
            defaults,
            restart_required: true,
            message: if cleared {
                "已清除这个模型的生成默认值；思考强度下一条消息生效，其余重启后生效".to_string()
            } else {
                "已保存这个模型的生成默认值；思考强度下一条消息生效，其余重启后生效".to_string()
            },
        })
    }

    /// Change the reasoning level for the running process.
    ///
    /// The level is also written as this model's saved default, so a restart
    /// comes back to the same choice. Temperature and the other generation
    /// defaults are preserved: this endpoint only owns one field.
    fn select_effort(&self, request: EffortRequest) -> Result<EffortReply, AdminError> {
        let effort = request.effort.trim().to_ascii_lowercase();
        if effort.len() > 32
            || effort
                .chars()
                .any(|c| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
        {
            return Err(AdminError::bad(
                "思考强度只能是小写的档位名（字母、数字、-、_）",
            ));
        }
        let mut cfg = self.lock_config()?;
        if !effort.is_empty() {
            let api = crate::llm_options(&cfg).api;
            if !matches!(
                api,
                Some(
                    agent_evolution_llm::Api::OpenAi
                        | agent_evolution_llm::Api::Responses
                        | agent_evolution_llm::Api::Codex
                )
            ) {
                return Err(AdminError::bad(
                    "思考强度只对 OpenAI/Responses 协议生效；当前线路没有这个字段",
                ));
            }
        }
        let model = self
            .inner
            .runtime_model
            .lock()
            .map_err(|_| AdminError::internal("the runtime model lock is poisoned"))?
            .trim()
            .to_string();
        if model.is_empty() {
            return Err(AdminError::bad("还没有模型：先选择一个模型再改思考强度"));
        }
        let current = cfg.model_defaults_for(&model).cloned().unwrap_or_default();
        let row = ModelDefaultConfig {
            model: model.clone(),
            temperature: current.temperature,
            top_p: current.top_p,
            max_output_tokens: current.max_output_tokens,
            reasoning_effort: effort.clone(),
        };
        let _write = self
            .inner
            .write_lock
            .lock()
            .map_err(|_| AdminError::internal("the provider write lock is poisoned"))?;
        let saved = write_model_defaults(&self.inner.path, &row)
            .map_err(|message| AdminError::internal(format!("保存思考强度失败：{message}")))?;
        *cfg = saved;
        if let Ok(mut live) = self.inner.runtime_effort.lock() {
            *live = effort.clone();
        }
        // A resident host froze its options when it was built; bumping the
        // epoch makes the next turn rebuild one that carries the new level.
        self.inner.model_epoch.fetch_add(1, Ordering::SeqCst);
        Ok(EffortReply {
            model,
            effort: effort.clone(),
            applied: true,
            message: if effort.is_empty() {
                "已恢复提供商的默认思考强度；下一条消息生效".to_string()
            } else {
                format!("思考强度已改为 {effort}；下一条消息生效")
            },
        })
    }

    fn select_model(&self, model: &str) -> Result<ModelSwitchReply, AdminError> {
        let model = model.trim();
        if model.is_empty() {
            return Err(AdminError::bad("model must not be empty"));
        }
        if model.len() > 512 {
            return Err(AdminError::bad("model id is too long"));
        }
        let mut cfg = self.lock_config()?;
        let _write = self
            .inner
            .write_lock
            .lock()
            .map_err(|_| AdminError::internal("the provider write lock is poisoned"))?;
        let saved = write_model(&self.inner.path, model)
            .map_err(|message| AdminError::internal(format!("保存模型失败：{message}")))?;
        *cfg = saved;
        {
            let mut live = self
                .inner
                .runtime_model
                .lock()
                .map_err(|_| AdminError::internal("the runtime model lock is poisoned"))?;
            *live = model.to_string();
        }
        // The new model may carry its own saved level. Keeping the previous
        // model's level would send a level this model never declared.
        if let Ok(mut live) = self.inner.runtime_effort.lock() {
            *live = cfg
                .model_defaults_for(model)
                .map(|row| row.reasoning_effort.trim().to_string())
                .unwrap_or_default();
        }
        self.inner.model_epoch.fetch_add(1, Ordering::SeqCst);
        Ok(ModelSwitchReply {
            model: model.to_string(),
            runtime: true,
            message: format!("已切换到 {model}；下一条消息生效"),
        })
    }

    fn current_model(&self) -> Result<CurrentModelReply, AdminError> {
        let live = self
            .inner
            .runtime_model
            .lock()
            .map_err(|_| AdminError::internal("the runtime model lock is poisoned"))?;
        Ok(CurrentModelReply {
            model: live.clone(),
            runtime: true,
        })
    }

    fn live_effort(&self) -> Option<String> {
        self.inner
            .runtime_effort
            .lock()
            .ok()
            .map(|live| live.trim().to_string())
    }
}

fn elapsed_ms(started: std::time::Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// One line for an operator, never the provider's body. The body can echo a
/// prompt, a header or a key fragment; the status and the error kind are the
/// only facts this panel needs.
fn probe_failure(
    error: agent_evolution_core::Error,
    provider: String,
    account: String,
    model: String,
    started: std::time::Instant,
) -> ProbeReply {
    // The public reply stays one line: a provider body can echo a prompt or a
    // key fragment. A maintainer chasing a transport failure on a hosted runner
    // can ask for the underlying error on stderr without changing the API.
    if std::env::var_os("AGENT_EVOLUTION_PROBE_DEBUG").is_some() {
        eprintln!(
            "provider probe failed: provider={provider} model={model} kind={:?} message={}",
            error.kind(),
            first_line(error.message())
        );
    }
    let status = agent_evolution_llm::provider_error(&error)
        .map(|provider| provider.status)
        .unwrap_or(0);
    let message = if status > 0 {
        format!("上游返回 HTTP {status}")
    } else {
        match error.kind() {
            agent_evolution_core::ErrorKind::Io => "连接失败；检查端点与网络".to_string(),
            agent_evolution_core::ErrorKind::Invalid => "线路配置无效".to_string(),
            agent_evolution_core::ErrorKind::Json => "上游返回了无法解析的响应".to_string(),
            _ => "请求失败".to_string(),
        }
    };
    ProbeReply {
        ok: false,
        provider,
        account,
        model,
        status,
        latency_ms: elapsed_ms(started),
        message,
    }
}

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or("").trim().to_string()
}

/// The same bounded diagnosis as a probe, for a catalogue request. `status` is
/// the upstream HTTP status when there was one; the provider body is never
/// echoed because it can contain an endpoint or an echoed key fragment.
fn catalog_failure(
    provider: String,
    account: String,
    started: std::time::Instant,
    error: agent_evolution_core::Error,
) -> CatalogReply {
    if std::env::var_os("AGENT_EVOLUTION_PROBE_DEBUG").is_some() {
        eprintln!(
            "provider catalogue failed: provider={provider} kind={:?} message={}",
            error.kind(),
            first_line(error.message())
        );
    }
    let status = agent_evolution_llm::provider_error(&error)
        .map(|provider| provider.status)
        .unwrap_or(0);
    let message = if status > 0 {
        format!("上游返回 HTTP {status}")
    } else {
        match error.kind() {
            agent_evolution_core::ErrorKind::Io => "连接失败；检查端点与网络".to_string(),
            agent_evolution_core::ErrorKind::Invalid => "线路配置无效".to_string(),
            agent_evolution_core::ErrorKind::Json => "上游返回了无法解析的模型目录".to_string(),
            _ => "获取模型目录失败".to_string(),
        }
    };
    CatalogReply {
        ok: false,
        provider,
        account,
        status,
        latency_ms: elapsed_ms(started),
        models: Vec::new(),
        truncated: false,
        message,
    }
}

/// Parse the login program's human lines into pollable state. It only keeps
/// `open:` and `code:`; everything else is discarded, so a token accidentally
/// printed by a provider cannot be echoed through the status route.
struct LineSink {
    pending: Vec<u8>,
    status: Arc<Mutex<OAuthStatus>>,
    provider: String,
}

impl LineSink {
    fn line(&mut self, line: &str) {
        let line = line.trim();
        let Ok(mut status) = self.status.lock() else {
            return;
        };
        if status.provider.is_empty() {
            status.provider = self.provider.clone();
        }
        if let Some(url) = line.strip_prefix("open:") {
            status.url = url.trim().to_string();
            status.state = "waiting".to_string();
            status.message = "等待浏览器授权".to_string();
        } else if let Some(code) = line.strip_prefix("code:") {
            status.code = code.trim().to_string();
            status.state = "waiting".to_string();
            status.message = "等待浏览器授权".to_string();
        }
    }
}

impl Write for LineSink {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.pending.extend_from_slice(data);
        while let Some(pos) = self.pending.iter().position(|byte| *byte == b'\n') {
            let line = String::from_utf8_lossy(&self.pending[..pos]).into_owned();
            self.pending.drain(..=pos);
            self.line(&line);
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Take the OS lock shared by every process that writes this `config.json`.
///
/// The in-process `write_lock` only serialises threads in one `agent-evolution` process.
/// Two processes patching different fields used to read the same old JSON and
/// let the later rename erase the earlier field. `File::lock` is advisory and
/// released when the handle drops (including on a crash), which is the same
/// pattern the OAuth token writer already uses.
fn lock_config(path: &Path) -> Result<fs::File, String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| format!("create {}: {err}", parent.display()))?;
    }
    let lock_path = path.with_extension("json.lock");
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .map_err(|err| format!("open {}: {err}", lock_path.display()))?;
    file.lock()
        .map_err(|err| format!("lock {}: {err}", lock_path.display()))?;
    Ok(file)
}

/// Patch and atomically replace `config.json`, preserving every field this
/// module does not own. The temporary file is validated by the same `Config`
/// loader the next process will use; only then is the old file replaced.
fn write_config(
    path: &Path,
    provider: &str,
    model: &str,
    oauth_preset: &str,
    account: &str,
) -> Result<Config, String> {
    // Hold the cross-process lock across read, patch, validate and rename.
    let _lock = lock_config(path)?;
    let raw = match fs::read(path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == io::ErrorKind::NotFound => b"{}".to_vec(),
        Err(err) => return Err(format!("read {}: {err}", path.display())),
    };
    let mut root: Value =
        serde_json::from_slice(&raw).map_err(|err| format!("parse {}: {err}", path.display()))?;
    let object = root
        .as_object_mut()
        .ok_or_else(|| format!("{} is not a JSON object", path.display()))?;
    object.insert("provider".to_string(), Value::String(provider.to_string()));
    if !model.trim().is_empty() {
        object.insert("model".to_string(), Value::String(model.trim().to_string()));
    }
    object.insert("baseUrl".to_string(), Value::String(String::new()));

    let oauth = object
        .entry("oauth".to_string())
        .or_insert_with(|| Value::Object(Default::default()));
    let oauth = oauth
        .as_object_mut()
        .ok_or_else(|| "oauth in config.json is not an object".to_string())?;
    for field in PRESET_FIELDS {
        oauth.remove(*field);
    }
    oauth.insert(
        "preset".to_string(),
        Value::String(oauth_preset.to_string()),
    );
    if account.trim().is_empty() {
        oauth.remove("account");
    } else {
        oauth.insert(
            "account".to_string(),
            Value::String(account.trim().to_string()),
        );
    }

    commit_config(path, &root)
}

/// Patch only `model`. This is the live model switch: it leaves the provider,
/// endpoint, OAuth preset and every other key alone, then commits through the
/// same validated temp-file path as the other writes.
fn write_model(path: &Path, model: &str) -> Result<Config, String> {
    let _lock = lock_config(path)?;
    let raw = match fs::read(path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == io::ErrorKind::NotFound => b"{}".to_vec(),
        Err(err) => return Err(format!("read {}: {err}", path.display())),
    };
    let mut root: Value =
        serde_json::from_slice(&raw).map_err(|err| format!("parse {}: {err}", path.display()))?;
    let object = root
        .as_object_mut()
        .ok_or_else(|| format!("{} is not a JSON object", path.display()))?;
    object.insert("model".to_string(), Value::String(model.trim().to_string()));
    commit_config(path, &root)
}

/// Patch only `modelDefaults` for one model. Every other key, including the
/// currently selected provider and endpoint, is preserved byte-for-byte as far
/// as `serde_json` round-tripping allows. An all-empty row deletes that model's
/// entry instead of writing a no-op object.
fn write_model_defaults(path: &Path, row: &ModelDefaultConfig) -> Result<Config, String> {
    let _lock = lock_config(path)?;
    let raw = match fs::read(path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == io::ErrorKind::NotFound => b"{}".to_vec(),
        Err(err) => return Err(format!("read {}: {err}", path.display())),
    };
    let mut root: Value =
        serde_json::from_slice(&raw).map_err(|err| format!("parse {}: {err}", path.display()))?;
    let object = root
        .as_object_mut()
        .ok_or_else(|| format!("{} is not a JSON object", path.display()))?;
    let rows = object
        .entry("modelDefaults".to_string())
        .or_insert_with(|| Value::Array(Vec::new()));
    let rows = rows
        .as_array_mut()
        .ok_or_else(|| "modelDefaults in config.json is not an array".to_string())?;
    let model = row.model.trim();
    rows.retain(|entry| {
        entry
            .get("model")
            .and_then(Value::as_str)
            .map(|value| value.trim() != model)
            .unwrap_or(true)
    });
    if !row.is_empty() {
        let mut encoded =
            serde_json::to_value(row).map_err(|err| format!("encode model defaults: {err}"))?;
        if let Some(object) = encoded.as_object_mut() {
            object.insert("model".to_string(), Value::String(model.to_string()));
        }
        rows.push(encoded);
    }
    if rows.is_empty() {
        object.remove("modelDefaults");
    }
    commit_config(path, &root)
}

/// Validate and atomically replace `config.json` from an already-patched root.
/// The caller holds the cross-process lock.
fn commit_config(path: &Path, root: &Value) -> Result<Config, String> {
    let encoded = serde_json::to_vec_pretty(root).map_err(|err| format!("encode config: {err}"))?;
    let temp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    {
        let mut temp_file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|err| format!("create {}: {err}", temp.display()))?;
        temp_file
            .write_all(&encoded)
            .map_err(|err| format!("write {}: {err}", temp.display()))?;
        // The rename is the commit point. Without this the name can point at
        // bytes the filesystem has not been told about.
        temp_file
            .sync_all()
            .map_err(|err| format!("sync {}: {err}", temp.display()))?;
    }
    let loaded = Config::load(&temp).map_err(|err| {
        let _ = fs::remove_file(&temp);
        format!("validate {}: {err}", temp.display())
    })?;
    loaded.validate().map_err(|err| {
        let _ = fs::remove_file(&temp);
        format!("validate {}: {err}", temp.display())
    })?;
    if path.exists() {
        let backup = path.with_extension("json.bak");
        fs::copy(path, &backup).map_err(|err| format!("backup {}: {err}", backup.display()))?;
    }
    fs::rename(&temp, path).map_err(|err| format!("replace {}: {err}", path.display()))?;
    Config::load(path).map_err(|err| format!("reload {}: {err}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "agent-evolution-provider-admin-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_initial(dir: &Path) -> (PathBuf, Config) {
        let path = dir.join("config.json");
        let raw = json!({
            "provider": "openai",
            "model": "old-model",
            "baseUrl": "https://old.example/v1",
            "dataDir": dir.to_string_lossy(),
            "unknown": { "keep": true },
            "oauth": {
                "preset": "anthropic",
                "clientId": "stale-client",
                "authorizeUrl": "https://old.example/authorize",
                "tokenFile": "custom-token.json",
                "region": "intl"
            }
        });
        fs::write(&path, serde_json::to_vec_pretty(&raw).unwrap()).unwrap();
        let cfg = Config::load(&path).unwrap();
        (path, cfg)
    }

    #[test]
    fn a_key_write_preserves_unknown_fields_and_clears_stale_preset_fields() {
        let dir = temp_dir("key");
        let (path, cfg) = write_initial(&dir);
        let admin = ProviderAdmin::new(path.clone(), cfg);
        let mutation = admin
            .set_key(KeyRequest {
                provider: "glm-coding-plan-key".into(),
                account: String::new(),
                key: "test-key-value".into(),
                model: "new-model".into(),
            })
            .unwrap();
        assert_eq!(mutation.provider, "glm-coding-plan-key");
        assert!(mutation.restart_required);

        let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["provider"], "glm-coding-plan-key");
        assert_eq!(saved["model"], "new-model");
        assert_eq!(saved["baseUrl"], "");
        assert_eq!(saved["unknown"]["keep"], true);
        assert_eq!(saved["oauth"]["preset"], "glm-coding-plan-key");
        assert!(saved["oauth"].get("clientId").is_none());
        assert!(saved["oauth"].get("authorizeUrl").is_none());
        assert_eq!(saved["oauth"]["tokenFile"], "custom-token.json");
        assert_eq!(saved["oauth"]["region"], "intl");
        assert!(path.with_extension("json.bak").exists());

        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("test-key-value"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_switch_uses_a_token_only_when_its_preset_matches_the_target() {
        let dir = temp_dir("select-match");
        let (path, cfg) = write_initial(&dir);
        let target = subscription::find("glm-coding-plan-key").expect("catalogue line");
        let target_cfg = ProviderAdmin::line_config(&cfg, target, "");
        crate::oauth::save_token_for(
            &target_cfg,
            &crate::oauth::StoredToken {
                access_token: "right-line-key".into(),
                preset: target.id.to_string(),
                ..crate::oauth::StoredToken::default()
            },
        )
        .expect("seed token");
        let admin = ProviderAdmin::new(path.clone(), cfg);
        let mutation = admin
            .select(SelectRequest {
                provider: target.id.to_string(),
                account: String::new(),
                model: "glm-new".into(),
            })
            .expect("matching token switches");
        assert_eq!(mutation.provider, target.id);
        let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["provider"], target.id);
        assert_eq!(saved["model"], "glm-new");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_switch_refuses_a_token_from_another_preset() {
        let dir = temp_dir("select-foreign");
        let (path, cfg) = write_initial(&dir);
        let target = subscription::find("glm-coding-plan-key").expect("catalogue line");
        let target_cfg = ProviderAdmin::line_config(&cfg, target, "");
        crate::oauth::save_token_for(
            &target_cfg,
            &crate::oauth::StoredToken {
                access_token: "foreign-line-key".into(),
                preset: "anthropic".into(),
                ..crate::oauth::StoredToken::default()
            },
        )
        .expect("seed foreign token");
        let admin = ProviderAdmin::new(path, cfg);
        let error = admin
            .select(SelectRequest {
                provider: target.id.to_string(),
                account: String::new(),
                model: String::new(),
            })
            .expect_err("foreign token must not switch");
        assert_eq!(
            error.kind,
            agent_evolution_server::providers_route::AdminErrorKind::Conflict
        );
        assert!(error.message.contains("anthropic"), "{}", error.message);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn selecting_a_line_without_its_own_token_is_a_conflict() {
        let dir = temp_dir("select");
        let (path, cfg) = write_initial(&dir);
        let admin = ProviderAdmin::new(path, cfg);
        let error = admin
            .select(SelectRequest {
                provider: "anthropic".into(),
                account: String::new(),
                model: String::new(),
            })
            .unwrap_err();
        assert_eq!(
            error.kind,
            agent_evolution_server::providers_route::AdminErrorKind::Conflict
        );
        assert!(error.message.contains("凭据"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_key_is_rejected_before_any_file_is_touched() {
        let dir = temp_dir("key-shape");
        let (path, cfg) = write_initial(&dir);
        let admin = ProviderAdmin::new(path.clone(), cfg);
        for key in [String::new(), "x".repeat(16_385), "line\nbreak".to_string()] {
            let error = admin
                .set_key(KeyRequest {
                    provider: "glm-coding-plan-key".into(),
                    account: String::new(),
                    key,
                    model: String::new(),
                })
                .expect_err("bad key must be refused");
            assert_eq!(
                error.kind,
                agent_evolution_server::providers_route::AdminErrorKind::BadRequest
            );
        }
        let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["provider"], "openai", "config must not be patched");
        assert!(!path.with_extension("json.bak").exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn an_api_key_line_does_not_start_a_browser_login() {
        let dir = temp_dir("oauth");
        let (path, cfg) = write_initial(&dir);
        let admin = ProviderAdmin::new(path, cfg);
        let error = admin
            .begin_oauth(OAuthRequest {
                provider: "glm-coding-plan-key".into(),
                account: String::new(),
            })
            .unwrap_err();
        assert_eq!(
            error.kind,
            agent_evolution_server::providers_route::AdminErrorKind::Conflict
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn concurrent_key_writes_never_leave_config_and_token_on_different_lines() {
        let dir = temp_dir("concurrent-keys");
        let path = dir.join("config.json");
        let a = "glm-coding-plan-key";
        let b = "glm-coding-plan-key-intl";
        let raw = json!({
            "provider": a,
            "dataDir": dir.to_string_lossy(),
            "oauth": { "preset": a }
        });
        fs::write(&path, serde_json::to_vec_pretty(&raw).unwrap()).unwrap();
        let cfg = Config::load(&path).expect("config");
        crate::oauth::save_api_key(&cfg, a, "seed-key").expect("seed key");
        let admin = Arc::new(ProviderAdmin::new(path.clone(), cfg));

        for _ in 0..25 {
            let one = Arc::clone(&admin);
            let two = Arc::clone(&admin);
            let first = std::thread::spawn(move || {
                one.set_key(KeyRequest {
                    provider: a.into(),
                    account: String::new(),
                    key: "key-a".into(),
                    model: String::new(),
                })
                .is_ok()
            });
            let second = std::thread::spawn(move || {
                two.set_key(KeyRequest {
                    provider: b.into(),
                    account: String::new(),
                    key: "key-b".into(),
                    model: String::new(),
                })
                .is_ok()
            });
            assert!(first.join().unwrap());
            assert!(second.join().unwrap());

            let saved = Config::load(&path).expect("reload");
            let line = subscription::find(&saved.provider).expect("known provider");
            let target = ProviderAdmin::line_config(&saved, line, "");
            let preset = crate::oauth::stored_preset(&target)
                .expect("read token")
                .expect("token present");
            assert_eq!(
                subscription::canonical_alias(&preset.to_ascii_lowercase()),
                subscription::canonical_alias(line.id),
                "config and token must name the same line"
            );
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn concurrent_config_writes_serialise_through_the_file_lock() {
        let dir = temp_dir("concurrent-config");
        let path = dir.join("config.json");
        let provider = "glm-coding-plan-key";
        let mut workers = Vec::new();
        for index in 0..16 {
            let path = path.clone();
            workers.push(std::thread::spawn(move || {
                write_config(&path, provider, &format!("model-{index}"), provider, "").map(|_| ())
            }));
        }
        for worker in workers {
            worker.join().expect("worker").expect("config write");
        }
        // Every writer owns the same `<pid>.tmp` name; without the OS lock the
        // second `create_new` would fail or one field would disappear.
        let saved = Config::load(&path).expect("the final file is valid");
        assert_eq!(saved.provider, provider);
        let leftovers = fs::read_dir(&dir)
            .expect("dir")
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(leftovers, 0, "a temp file survived the last rename");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn switching_back_to_a_line_keeps_its_own_api_key() {
        let dir = temp_dir("switch-back");
        let path = dir.join("config.json");
        let a = "glm-coding-plan-key";
        let b = "glm-coding-plan-key-intl";
        let raw = json!({
            "provider": a,
            "dataDir": dir.to_string_lossy(),
            "oauth": { "preset": a }
        });
        fs::write(&path, serde_json::to_vec_pretty(&raw).unwrap()).unwrap();
        let cfg = Config::load(&path).expect("config");
        let admin = ProviderAdmin::new(path.clone(), cfg);

        admin
            .set_key(KeyRequest {
                provider: a.into(),
                account: String::new(),
                key: "key-a".into(),
                model: String::new(),
            })
            .expect("write key a");
        admin
            .set_key(KeyRequest {
                provider: b.into(),
                account: String::new(),
                key: "key-b".into(),
                model: String::new(),
            })
            .expect("write key b");
        admin
            .select(SelectRequest {
                provider: a.into(),
                account: String::new(),
                model: String::new(),
            })
            .expect("switch back to a without logging in again");
        let after_a = Config::load(&path).expect("reload");
        assert_eq!(after_a.provider, a);
        let a_cfg =
            ProviderAdmin::line_config(&after_a, subscription::find(a).expect("a line"), "");
        assert_eq!(
            crate::oauth::stored_preset(&a_cfg)
                .expect("read a token")
                .as_deref(),
            Some(a)
        );

        admin
            .select(SelectRequest {
                provider: b.into(),
                account: String::new(),
                model: String::new(),
            })
            .expect("switch back to b without logging in again");
        let after_b = Config::load(&path).expect("reload");
        assert_eq!(after_b.provider, b);
        let b_cfg =
            ProviderAdmin::line_config(&after_b, subscription::find(b).expect("b line"), "");
        assert_eq!(
            crate::oauth::stored_preset(&b_cfg)
                .expect("read b token")
                .as_deref(),
            Some(b)
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_named_account_keeps_its_own_key_and_switches_back() {
        let dir = temp_dir("named-accounts");
        let path = dir.join("config.json");
        let line = "glm-coding-plan-key";
        let raw = json!({
            "provider": line,
            "dataDir": dir.to_string_lossy(),
            "oauth": { "preset": line }
        });
        fs::write(&path, serde_json::to_vec_pretty(&raw).unwrap()).unwrap();
        let cfg = Config::load(&path).expect("config");
        let admin = ProviderAdmin::new(path.clone(), cfg);

        let work = admin
            .set_key(KeyRequest {
                provider: line.into(),
                account: "work".into(),
                key: "work-key".into(),
                model: String::new(),
            })
            .expect("write named account");
        assert_eq!(work.account, "work");
        let saved = Config::load(&path).expect("reload");
        assert_eq!(saved.oauth.account, "work");
        assert!(dir
            .join("oauth")
            .join(format!("{line}.work.json"))
            .is_file());

        admin
            .set_key(KeyRequest {
                provider: line.into(),
                account: String::new(),
                key: "default-key".into(),
                model: String::new(),
            })
            .expect("write default account");
        assert_eq!(
            Config::load(&path).expect("reload").oauth.account,
            "",
            "the default account is the empty account"
        );

        admin
            .select(SelectRequest {
                provider: line.into(),
                account: "work".into(),
                model: String::new(),
            })
            .expect("switch back to named account");
        let after = Config::load(&path).expect("reload");
        assert_eq!(after.oauth.account, "work");
        let target = ProviderAdmin::line_config(&after, subscription::find(line).unwrap(), "work");
        assert_eq!(
            crate::oauth::stored_preset(&target).expect("read named token"),
            Some(line.to_string())
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn an_invalid_or_explicit_file_account_is_rejected_before_writing() {
        let dir = temp_dir("account-shape");
        let shape_path = dir.join("shape.json");
        let line = "glm-coding-plan-key";
        let raw = json!({
            "provider": line,
            "dataDir": dir.to_string_lossy(),
            "oauth": { "preset": line }
        });
        fs::write(&shape_path, serde_json::to_vec_pretty(&raw).unwrap()).unwrap();
        let shape_cfg = Config::load(&shape_path).expect("shape config");
        let shape_admin = ProviderAdmin::new(shape_path.clone(), shape_cfg);
        let error = shape_admin
            .set_key(KeyRequest {
                provider: line.into(),
                account: "../escape".into(),
                key: "key".into(),
                model: String::new(),
            })
            .expect_err("path-like account");
        assert_eq!(
            error.kind,
            agent_evolution_server::providers_route::AdminErrorKind::BadRequest
        );
        assert!(!shape_path.with_extension("json.bak").exists());
        assert!(!dir.join("oauth").join(format!("{line}.json")).exists());

        let (path, cfg) = write_initial(&dir);
        let admin = ProviderAdmin::new(path.clone(), cfg);
        let error = admin
            .set_key(KeyRequest {
                provider: line.into(),
                account: "work".into(),
                key: "key".into(),
                model: String::new(),
            })
            .expect_err("tokenFile cannot be combined with account");
        assert_eq!(
            error.kind,
            agent_evolution_server::providers_route::AdminErrorKind::BadRequest
        );
        assert!(error.message.contains("tokenFile"), "{}", error.message);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_late_login_does_not_undo_a_same_line_account_or_gateway_edit() {
        let dir = temp_dir("oauth-same-line-race");
        let path = dir.join("config.json");
        let line = "openai-codex";
        let raw = json!({
            "provider": line,
            "baseUrl": "",
            "dataDir": dir.to_string_lossy(),
            "oauth": { "preset": line, "account": "work" }
        });
        fs::write(&path, serde_json::to_vec_pretty(&raw).unwrap()).unwrap();
        let before = Config::load(&path).expect("config");
        let start = StartLine::capture(&before);
        let target = subscription::find(line).expect("catalogue line");
        let token = crate::oauth::StoredToken {
            access_token: "late-token".into(),
            preset: target.id.into(),
            ..crate::oauth::StoredToken::default()
        };

        let mut account_changed = before.clone();
        account_changed.oauth.account = "personal".into();
        let account_admin = ProviderAdmin::new(path.clone(), account_changed);
        let error = account_admin
            .inner
            .finish_oauth(target, &token, &start)
            .expect_err("a same-line account edit must win");
        assert!(error.contains("当前线路已切换"), "{error}");

        let mut gateway_changed = before.clone();
        gateway_changed.base_url = "https://gateway.example/v1".into();
        let gateway_admin = ProviderAdmin::new(path.clone(), gateway_changed);
        let error = gateway_admin
            .inner
            .finish_oauth(target, &token, &start)
            .expect_err("a same-line gateway edit must win");
        assert!(error.contains("当前线路已切换"), "{error}");

        let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["provider"], line);
        assert_eq!(saved["oauth"]["account"], "work");
        assert_eq!(saved["baseUrl"], "");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_login_that_finishes_after_a_switch_does_not_steal_the_config() {
        let dir = temp_dir("oauth-switch-race");
        let path = dir.join("config.json");
        let raw = json!({
            "provider": "anthropic",
            "dataDir": dir.to_string_lossy(),
            "oauth": { "preset": "anthropic" }
        });
        fs::write(&path, serde_json::to_vec_pretty(&raw).unwrap()).unwrap();
        let cfg = Config::load(&path).expect("config");
        let mut before_switch = cfg.clone();
        before_switch.provider = "openai-codex".into();
        before_switch.oauth.preset = "openai-codex".into();
        let start = StartLine::capture(&before_switch);
        let admin = ProviderAdmin::new(path.clone(), cfg);
        let target = subscription::find("openai-codex").expect("catalogue line");
        let token = crate::oauth::StoredToken {
            access_token: "late-token".into(),
            preset: target.id.into(),
            ..crate::oauth::StoredToken::default()
        };
        let error = admin
            .inner
            .finish_oauth(target, &token, &start)
            .expect_err("a later switch must win");
        assert!(error.contains("当前线路已切换"), "{error}");
        let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["provider"], "anthropic");
        assert_eq!(saved["oauth"]["preset"], "anthropic");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_login_that_started_on_another_line_applies_when_nothing_changed() {
        let dir = temp_dir("oauth-start-other");
        let path = dir.join("config.json");
        let raw = json!({
            "provider": "anthropic",
            "dataDir": dir.to_string_lossy(),
            "oauth": { "preset": "anthropic" }
        });
        fs::write(&path, serde_json::to_vec_pretty(&raw).unwrap()).unwrap();
        let cfg = Config::load(&path).expect("config");
        let start = StartLine::capture(&cfg);
        let admin = ProviderAdmin::new(path.clone(), cfg);
        let target = subscription::find("openai-codex").expect("catalogue line");
        let token = crate::oauth::StoredToken {
            access_token: "new-token".into(),
            preset: target.id.into(),
            ..crate::oauth::StoredToken::default()
        };
        admin
            .inner
            .finish_oauth(target, &token, &start)
            .expect("unchanged config accepts the login");
        let saved = Config::load(&path).expect("reload");
        assert_eq!(saved.provider, target.id);
        assert_eq!(saved.oauth.preset, target.id);
        let target_cfg = ProviderAdmin::line_config(&saved, target, "");
        assert_eq!(
            crate::oauth::stored_preset(&target_cfg)
                .expect("read token")
                .as_deref(),
            Some(target.id)
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn model_defaults_write_preserves_the_line_and_can_be_cleared() {
        let dir = temp_dir("model-defaults");
        let (path, cfg) = write_initial(&dir);
        let admin = ProviderAdmin::new(path.clone(), cfg);

        let reply = admin
            .write_defaults(DefaultsRequest {
                provider: String::new(),
                model: String::new(),
                temperature: Some(0.3),
                top_p: Some(0.9),
                max_output_tokens: 2048,
                reasoning_effort: "high".into(),
            })
            .expect("defaults write");
        assert_eq!(reply.model, "old-model");
        assert_eq!(reply.defaults.temperature, Some(0.3));
        assert!(reply.restart_required);

        let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            saved["provider"], "openai",
            "the selected line must not move"
        );
        assert_eq!(saved["baseUrl"], "https://old.example/v1");
        assert_eq!(saved["oauth"]["preset"], "anthropic");
        assert_eq!(saved["modelDefaults"][0]["model"], "old-model");
        assert_eq!(saved["modelDefaults"][0]["temperature"], 0.3);
        assert_eq!(saved["modelDefaults"][0]["topP"], 0.9);
        assert_eq!(saved["modelDefaults"][0]["maxOutputTokens"], 2048);
        assert_eq!(saved["modelDefaults"][0]["reasoningEffort"], "high");
        assert!(path.with_extension("json.bak").exists());

        let bad = admin
            .write_defaults(DefaultsRequest {
                provider: String::new(),
                model: "old-model".into(),
                temperature: Some(3.0),
                top_p: None,
                max_output_tokens: 0,
                reasoning_effort: String::new(),
            })
            .expect_err("3.0 is not a valid temperature");
        assert!(bad.message.contains("temperature"), "{}", bad.message);

        admin
            .write_defaults(DefaultsRequest {
                provider: String::new(),
                model: "old-model".into(),
                temperature: None,
                top_p: None,
                max_output_tokens: 0,
                reasoning_effort: String::new(),
            })
            .expect("clear row");
        let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert!(
            saved.get("modelDefaults").is_none(),
            "an empty row must be removed, not kept as a no-op: {saved}"
        );
        assert_eq!(saved["unknown"]["keep"], true);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn model_switch_writes_only_the_id_and_moves_runtime_state() {
        let dir = temp_dir("model-switch");
        let (path, cfg) = write_initial(&dir);
        let runtime = Arc::new(Mutex::new("old-model".to_string()));
        let epoch = Arc::new(AtomicU64::new(0));
        let admin = ProviderAdmin::with_runtime_model(
            path.clone(),
            cfg,
            Arc::clone(&runtime),
            Arc::clone(&epoch),
        );

        let reply = admin.select_model("new-model").expect("switch model");
        assert_eq!(reply.model, "new-model");
        assert!(reply.runtime);
        assert!(reply.message.contains("new-model"));

        let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["model"], "new-model");
        assert_eq!(saved["provider"], "openai", "the line must not move");
        assert_eq!(saved["baseUrl"], "https://old.example/v1");
        assert_eq!(saved["oauth"]["preset"], "anthropic");
        assert_eq!(saved["unknown"]["keep"], true);
        assert_eq!(*runtime.lock().unwrap(), "new-model");
        assert_eq!(epoch.load(Ordering::SeqCst), 1);
        let current = admin.current_model().expect("read running model");
        assert_eq!(current.model, "new-model");
        assert!(current.runtime);

        let bad = admin.select_model("   ").expect_err("empty id is refused");
        assert!(bad.message.contains("empty"), "{}", bad.message);
        assert_eq!(
            epoch.load(Ordering::SeqCst),
            1,
            "a refused switch is not a bump"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn effort_switch_keeps_the_other_defaults_and_moves_runtime_state() {
        let dir = temp_dir("effort-switch");
        let (path, cfg) = write_initial(&dir);
        let runtime_model = Arc::new(Mutex::new("old-model".to_string()));
        let epoch = Arc::new(AtomicU64::new(0));
        let effort = Arc::new(Mutex::new(String::new()));
        let admin = ProviderAdmin::with_runtime_state(
            path.clone(),
            cfg,
            Arc::clone(&runtime_model),
            Arc::clone(&epoch),
            Arc::clone(&effort),
        );
        admin
            .write_defaults(DefaultsRequest {
                provider: String::new(),
                model: "old-model".into(),
                temperature: Some(0.4),
                top_p: Some(0.8),
                max_output_tokens: 4096,
                reasoning_effort: String::new(),
            })
            .expect("seed defaults");

        let reply = admin
            .select_effort(EffortRequest {
                effort: "LOW".into(),
            })
            .expect("set effort");
        assert_eq!(reply.model, "old-model");
        assert_eq!(reply.effort, "low", "levels are stored lower-case");
        assert!(reply.applied);
        assert_eq!(*effort.lock().unwrap(), "low");
        assert_eq!(admin.live_effort().as_deref(), Some("low"));

        let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["modelDefaults"][0]["reasoningEffort"], "low");
        assert_eq!(
            saved["modelDefaults"][0]["temperature"], 0.4,
            "an effort change must not clear the other defaults"
        );
        assert_eq!(saved["modelDefaults"][0]["topP"], 0.8);
        assert_eq!(saved["modelDefaults"][0]["maxOutputTokens"], 4096);
        assert_eq!(saved["model"], "old-model", "the model must not move");

        let bad = admin
            .select_effort(EffortRequest {
                effort: "high effort".into(),
            })
            .expect_err("a space is not a level id");
        assert!(bad.message.contains("档位"), "{}", bad.message);
        let _ = fs::remove_dir_all(dir);
    }
}
