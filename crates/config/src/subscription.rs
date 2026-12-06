//! Built-in subscription lines and their wire facts.
//!
//! A subscription line is more than a provider name: it fixes the wire dialect
//! (OpenAI Chat Completions, OpenAI Responses, or Anthropic Messages), the
//! upstream base URL, and how the operator proves who they are. Keeping those
//! facts in one table means `provider`, `oauth.preset`, `agent-evolution auth login` and
//! `config.validate` cannot drift apart.
//!
//! Lines whose login is a browser/device flow still get their OAuth endpoints
//! filled by [`crate::OAuthConfig::resolved`]. Lines marked [`AuthKind::ApiKey`]
//! have no OAuth registration: `agent-evolution auth login` reads `AGENT_EVOLUTION_API_KEY` once
//! and stores it in the token file, and `AGENT_EVOLUTION_API_KEY` alone is enough for a
//! request when no token file exists.

/// The wire dialect a line speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireApi {
    /// OpenAI Chat Completions (`/chat/completions`).
    OpenAi,
    /// OpenAI Responses (`/responses`).
    Responses,
    /// OpenAI Codex's Responses variant with its own account header.
    Codex,
    /// Anthropic Messages (`/messages`).
    Anthropic,
}

impl WireApi {
    /// The spelling used by `config.provider`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Responses => "responses",
            Self::Codex => "codex",
            Self::Anthropic => "anthropic",
        }
    }
}

/// How a line authenticates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthKind {
    /// A static provider key. `agent-evolution auth login` stores `AGENT_EVOLUTION_API_KEY`.
    ApiKey,
    /// An OAuth flow whose public endpoints are filled by `OAuthConfig::resolved`.
    OAuth,
    /// WorkBuddy's browser state/poll flow.
    WorkBuddy,
}

/// One built-in subscription line.
#[derive(Debug, Clone, Copy)]
pub struct SubscriptionLine {
    /// Canonical id.
    pub id: &'static str,
    /// Human label used in diagnostics and docs.
    pub label: &'static str,
    /// Wire dialect.
    pub api: WireApi,
    /// Default base URL. Empty means the token names it (WorkBuddy, Copilot).
    pub base_url: &'static str,
    /// Authentication kind.
    pub auth: AuthKind,
}

impl SubscriptionLine {
    /// True when `agent-evolution auth login` can persist this line with an API key.
    pub const fn is_api_key(&self) -> bool {
        matches!(self.auth, AuthKind::ApiKey)
    }
}

/// Every built-in line. Order is the order shown in diagnostics.
///
/// The endpoints are the ones the official clients use; the path suffixes are
/// part of the base where the upstream expects them (`/v1`, `/compatible-mode/v1`,
/// `/api/coding/paas/v4`, and so on), because `agent-evolution-llm` appends only
/// `/chat/completions`, `/responses` or `/messages`.
pub const LINES: &[SubscriptionLine] = &[
    // Existing OAuth subscriptions.
    SubscriptionLine {
        id: "anthropic",
        label: "Claude subscription",
        api: WireApi::Anthropic,
        base_url: "https://api.anthropic.com/v1",
        auth: AuthKind::OAuth,
    },
    SubscriptionLine {
        id: "openai-codex",
        label: "ChatGPT / Codex",
        api: WireApi::Codex,
        base_url: "https://chatgpt.com/backend-api/codex",
        auth: AuthKind::OAuth,
    },
    SubscriptionLine {
        id: "kimi",
        label: "Kimi Code",
        api: WireApi::OpenAi,
        base_url: "https://api.kimi.com/coding",
        auth: AuthKind::OAuth,
    },
    SubscriptionLine {
        id: "xai",
        label: "xAI / Grok",
        api: WireApi::Responses,
        base_url: "https://api.x.ai/v1",
        auth: AuthKind::OAuth,
    },
    SubscriptionLine {
        id: "openrouter",
        label: "OpenRouter",
        api: WireApi::OpenAi,
        base_url: "https://openrouter.ai/api/v1",
        auth: AuthKind::OAuth,
    },
    SubscriptionLine {
        id: "github-copilot",
        label: "GitHub Copilot",
        api: WireApi::OpenAi,
        base_url: "https://api.individual.githubcopilot.com",
        auth: AuthKind::OAuth,
    },
    // Subscription lines migrated from DSH.
    SubscriptionLine {
        id: "workbuddy",
        label: "WorkBuddy / CodeBuddy",
        api: WireApi::OpenAi,
        base_url: "",
        auth: AuthKind::WorkBuddy,
    },
    SubscriptionLine {
        id: "relayone",
        label: "RelayOne",
        api: WireApi::OpenAi,
        base_url: "https://z1rry.cyou/v1",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "opencode-zen",
        label: "OpenCode Zen",
        api: WireApi::Responses,
        base_url: "https://opencode.ai/zen/v1",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "minimax-code",
        label: "MiniMax Code (CN)",
        api: WireApi::Anthropic,
        base_url: "https://agent.minimax.cn/mavis/api/v1/llm/v1",
        auth: AuthKind::OAuth,
    },
    SubscriptionLine {
        id: "minimax-code-global",
        label: "MiniMax Code (global)",
        api: WireApi::Anthropic,
        base_url: "https://agent.minimax.io/mavis/api/v1/llm/v1",
        auth: AuthKind::OAuth,
    },
    SubscriptionLine {
        id: "glm-coding-plan",
        label: "GLM Coding Plan (BigModel)",
        api: WireApi::OpenAi,
        base_url: "https://open.bigmodel.cn/api/coding/paas/v4",
        auth: AuthKind::OAuth,
    },
    SubscriptionLine {
        id: "glm-coding-plan-intl",
        label: "GLM Coding Plan (Z.ai international)",
        api: WireApi::OpenAi,
        base_url: "https://api.z.ai/api/coding/paas/v4",
        auth: AuthKind::OAuth,
    },
    SubscriptionLine {
        id: "glm-coding-plan-key",
        label: "GLM Coding Plan API key (BigModel)",
        api: WireApi::OpenAi,
        base_url: "https://open.bigmodel.cn/api/coding/paas/v4",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "glm-coding-plan-key-intl",
        label: "GLM Coding Plan API key (Z.ai international)",
        api: WireApi::OpenAi,
        base_url: "https://api.z.ai/api/coding/paas/v4",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "claude-api",
        label: "Claude API",
        api: WireApi::Anthropic,
        base_url: "https://api.anthropic.com/v1",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "cline-pass",
        label: "Cline Pass",
        api: WireApi::OpenAi,
        base_url: "https://api.cline.bot/api/v1",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "command-code",
        label: "Command Code",
        api: WireApi::OpenAi,
        base_url: "https://api.commandcode.ai/provider/v1",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "opendesign",
        label: "OpenDesign",
        api: WireApi::OpenAi,
        base_url: "https://amr-link.open-design.ai/v1",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "qianwen-token-plan",
        label: "Qwen Token Plan",
        api: WireApi::OpenAi,
        base_url: "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "alibaba-token-plan",
        label: "Alibaba Cloud Bailian Token Plan",
        api: WireApi::OpenAi,
        base_url: "https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "alibaba-token-plan-intl",
        label: "Alibaba Cloud Token Plan (international)",
        api: WireApi::OpenAi,
        base_url: "https://token-plan.ap-southeast-1.maas.aliyuncs.com/compatible-mode/v1",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "qwen-cloud-token-plan",
        label: "Qwen Cloud Token Plan",
        api: WireApi::OpenAi,
        base_url: "https://token-plan.maas.qwencloudapi.com/compatible-mode/v1",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "tencent-tokenhub",
        label: "Tencent TokenHub",
        api: WireApi::OpenAi,
        base_url: "https://tokenhub.tencentmaas.com/plan/v3",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "tencent-tokenhub-intl",
        label: "Tencent TokenHub (international)",
        api: WireApi::OpenAi,
        base_url: "https://tokenhub-intl.tencentmaas.com/plan/v3",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "xiaomi-mimo",
        label: "Xiaomi MiMo Token Plan",
        api: WireApi::OpenAi,
        base_url: "https://token-plan-cn.xiaomimimo.com/v1",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "xiaomi-mimo-sgp",
        label: "Xiaomi MiMo Token Plan (Singapore)",
        api: WireApi::OpenAi,
        base_url: "https://token-plan-sgp.xiaomimimo.com/v1",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "xiaomi-mimo-ams",
        label: "Xiaomi MiMo Token Plan (Amsterdam)",
        api: WireApi::OpenAi,
        base_url: "https://token-plan-ams.xiaomimimo.com/v1",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "volcengine-ark",
        label: "Volcengine Ark coding plan",
        api: WireApi::OpenAi,
        base_url: "https://ark.cn-beijing.volces.com/api/coding/v3",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "volcengine-ark-agent",
        label: "Volcengine Ark agent plan",
        api: WireApi::OpenAi,
        base_url: "https://ark.cn-beijing.volces.com/api/plan/v3",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "qianfan-token-plan",
        label: "Baidu Qianfan Token Plan",
        api: WireApi::OpenAi,
        base_url: "https://qianfan.baidubce.com/v2/tokenplan/personal",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "qianfan-token-plan-team",
        label: "Baidu Qianfan Token Plan (team)",
        api: WireApi::OpenAi,
        base_url: "https://qianfan.baidubce.com/v2/tokenplan/team",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "longcat",
        label: "LongCat",
        api: WireApi::OpenAi,
        base_url: "https://api.longcat.chat/openai/v1",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "opencode-go",
        label: "OpenCode Go",
        api: WireApi::OpenAi,
        base_url: "https://opencode.ai/inference/go/openai/v1",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "ollama",
        label: "Ollama Cloud",
        api: WireApi::OpenAi,
        base_url: "https://ollama.com/v1",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "step-code",
        label: "Step Code (Step Plan, CN)",
        api: WireApi::OpenAi,
        base_url: "https://api.stepfun.com/step_plan/v1",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "step-code-oversea",
        label: "Step Code (Step Plan, international)",
        api: WireApi::OpenAi,
        base_url: "https://api.stepfun.ai/step_plan/v1",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "step-platform",
        label: "Step platform (CN)",
        api: WireApi::OpenAi,
        base_url: "https://api.stepfun.com/v1",
        auth: AuthKind::ApiKey,
    },
    SubscriptionLine {
        id: "step-platform-oversea",
        label: "Step platform (international)",
        api: WireApi::OpenAi,
        base_url: "https://api.stepfun.ai/v1",
        auth: AuthKind::ApiKey,
    },
];

/// Resolve a line by canonical id or a compatibility alias.
///
/// Aliases are input-only: the returned line always carries the canonical id,
/// so a token file written by one spelling is readable by another process using
/// a different one.
pub fn find(name: &str) -> Option<&'static SubscriptionLine> {
    let lower = name.trim().to_ascii_lowercase();
    let canonical = canonical_alias(lower.as_str());
    LINES.iter().find(|line| line.id == canonical)
}

/// Map every accepted spelling to the canonical id.
pub fn canonical_alias(name: &str) -> &str {
    match name {
        "claude" => "anthropic",
        "claude-subscription" => "anthropic",
        "codex" => "openai-codex",
        "codex-chatgpt" => "openai-codex",
        "kimi-coding" => "kimi",
        "kimi-code" => "kimi",
        "grok" => "xai",
        "copilot" => "github-copilot",
        "workbuddy-cn" | "workbuddy-subscription" => "workbuddy",
        "opencode" => "opencode-zen",
        "minimax" | "minimax-coding" => "minimax-code",
        "minimax-global" | "minimax-code-intl" => "minimax-code-global",
        "glm" | "zcode" | "zai-coding" => "glm-coding-plan",
        "glm-intl" | "zai" => "glm-coding-plan-intl",
        "glm-key" | "zcode-key" => "glm-coding-plan-key",
        "glm-key-intl" | "zai-key" => "glm-coding-plan-key-intl",
        "qwen-token-plan" | "qianwen" => "qianwen-token-plan",
        "bailian-token-plan" => "alibaba-token-plan",
        "ark" => "volcengine-ark",
        "step-plan" => "step-code",
        "step-plan-oversea" => "step-code-oversea",
        _ => name,
    }
}

/// All API-key line ids, for diagnostics and tests.
pub fn api_key_lines() -> impl Iterator<Item = &'static SubscriptionLine> {
    LINES.iter().filter(|line| line.is_api_key())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_resolve_to_one_canonical_line() {
        for (alias, canonical) in [
            ("claude", "anthropic"),
            ("codex", "openai-codex"),
            ("opencode", "opencode-zen"),
            ("qwen-token-plan", "qianwen-token-plan"),
            ("step-plan", "step-code"),
            ("glm", "glm-coding-plan"),
            ("zai", "glm-coding-plan-intl"),
            ("minimax", "minimax-code"),
        ] {
            assert_eq!(find(alias).map(|line| line.id), Some(canonical));
        }
    }

    #[test]
    fn every_line_has_a_unique_id_and_a_usable_base_or_a_token_base() {
        let mut seen = std::collections::BTreeSet::new();
        for line in LINES {
            assert!(
                seen.insert(line.id),
                "duplicate subscription id {}",
                line.id
            );
            assert!(!line.id.is_empty());
            assert!(!line.label.is_empty());
            if line.auth == AuthKind::ApiKey || line.auth == AuthKind::OAuth {
                assert!(
                    line.base_url.starts_with("https://"),
                    "{} has no https base",
                    line.id
                );
            }
        }
    }

    #[test]
    fn api_key_lines_cover_the_static_key_lines() {
        let ids: Vec<_> = api_key_lines().map(|line| line.id).collect();
        for wanted in [
            "relayone",
            "opencode-zen",
            "claude-api",
            "cline-pass",
            "command-code",
            "opendesign",
            "glm-coding-plan-key",
            "glm-coding-plan-key-intl",
            "qianwen-token-plan",
            "alibaba-token-plan",
            "tencent-tokenhub",
            "xiaomi-mimo",
            "volcengine-ark",
            "qianfan-token-plan",
            "longcat",
            "opencode-go",
            "ollama",
            "step-code",
        ] {
            assert!(ids.contains(&wanted), "missing API-key line {wanted}");
        }
    }
}
