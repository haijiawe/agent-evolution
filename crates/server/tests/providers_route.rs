//! `GET /api/providers` against a real loopback listener.
//!
//! The route is a serialiser, not a reader: the fixture hands it a finished
//! snapshot and the test checks the JSON shape. The separate guarantee that
//! building the snapshot never reads a secret lives with the CLI builder, where
//! the filesystem and environment are actually touched.

mod common;

use agent_evolution_server::providers_route::{
    Admin, AdminError, KeyRequest, Mutation, OAuthRequest, OAuthStart, OAuthStatus, ProbeReply,
    ProbeRequest, SelectRequest,
};
use agent_evolution_server::{ProviderLine, ProviderReport, ProviderRoute};
use common::Fixture;
use serde_json::Value;
use std::sync::Arc;

struct FakeAdmin;

impl Admin for FakeAdmin {
    fn select(&self, request: SelectRequest) -> Result<Mutation, AdminError> {
        Ok(Mutation {
            provider: request.provider,
            account: request.account,
            label: "Fake line".into(),
            model: request.model,
            restart_required: true,
            message: "written".into(),
        })
    }

    fn set_key(&self, request: KeyRequest) -> Result<Mutation, AdminError> {
        Ok(Mutation {
            provider: request.provider,
            account: request.account,
            label: "Fake line".into(),
            model: request.model,
            restart_required: true,
            message: "key written".into(),
        })
    }

    fn begin_oauth(&self, request: OAuthRequest) -> Result<OAuthStart, AdminError> {
        Ok(OAuthStart {
            id: "login-1".into(),
            provider: request.provider,
            account: request.account,
            state: "starting".into(),
        })
    }

    fn oauth_status(&self, id: &str) -> Result<OAuthStatus, AdminError> {
        if id != "login-1" {
            return Err(AdminError::not_found("no such browser login"));
        }
        Ok(OAuthStatus {
            id: "login-1".into(),
            provider: "anthropic".into(),
            account: String::new(),
            state: "waiting".into(),
            url: "https://example.test/authorize".into(),
            code: "ABCD".into(),
            message: "waiting".into(),
        })
    }

    fn probe(&self, request: ProbeRequest) -> Result<ProbeReply, AdminError> {
        Ok(ProbeReply {
            ok: true,
            provider: if request.provider.is_empty() {
                "anthropic".into()
            } else {
                request.provider
            },
            account: request.account,
            model: request.model,
            status: 200,
            latency_ms: 7,
            message: "线路已响应".into(),
        })
    }
}

fn snapshot() -> ProviderReport {
    ProviderReport {
        available: true,
        provider: "anthropic".into(),
        account: "work".into(),
        account_separated: true,
        label: "Claude subscription".into(),
        model: "claude-sonnet-4".into(),
        api: "anthropic".into(),
        endpoint: "api.anthropic.com".into(),
        auth: "oauth".into(),
        credential: "token-file".into(),
        context_window_tokens: 200_000,
        max_output_tokens: 8_192,
        fallback: vec![ProviderRoute {
            name: "backup".into(),
            provider: "openai".into(),
            model: "gpt-backup".into(),
            endpoint: "api.openai.com".into(),
            auth: "api-key".into(),
            credential: "environment".into(),
        }],
        lines: vec![ProviderLine {
            id: "anthropic".into(),
            label: "Claude subscription".into(),
            api: "anthropic".into(),
            endpoint: "api.anthropic.com".into(),
            auth: "oauth".into(),
            active: true,
            accounts: vec![
                agent_evolution_server::ProviderAccount {
                    id: String::new(),
                    label: "默认".into(),
                    active: false,
                },
                agent_evolution_server::ProviderAccount {
                    id: "work".into(),
                    label: "work".into(),
                    active: true,
                },
            ],
        }],
        note: "snapshot".into(),
    }
}

#[test]
fn serves_the_snapshot_without_a_secret() {
    let fixture = Fixture::with(
        "agent-evolution-providers",
        "snapshot",
        "providers-test",
        |options| {
            options.providers = snapshot();
        },
    );
    let (status, body) = fixture.call("GET", "/api/providers", None);
    assert_eq!(status, 200, "{body}");
    let value: Value = serde_json::from_str(&body).expect("json");
    assert_eq!(value["available"], true);
    assert_eq!(value["provider"], "anthropic");
    assert_eq!(value["account"], "work");
    assert_eq!(value["accountSeparated"], true);
    assert_eq!(value["label"], "Claude subscription");
    assert_eq!(value["model"], "claude-sonnet-4");
    assert_eq!(value["api"], "anthropic");
    assert_eq!(value["endpoint"], "api.anthropic.com");
    assert_eq!(value["auth"], "oauth");
    assert_eq!(value["credential"], "token-file");
    assert_eq!(value["contextWindowTokens"], 200_000);
    assert_eq!(value["maxOutputTokens"], 8_192);
    assert_eq!(value["fallback"][0]["name"], "backup");
    assert_eq!(value["fallback"][0]["credential"], "environment");
    assert_eq!(value["lines"][0]["active"], true);
    assert!(value["note"]
        .as_str()
        .unwrap_or_default()
        .contains("snapshot"));
    assert!(
        !body.to_ascii_lowercase().contains("secret"),
        "the route must never grow a secret field: {body}"
    );
}

#[test]
fn a_server_without_a_snapshot_says_so_instead_of_inventing_a_line() {
    let fixture = Fixture::start("agent-evolution-providers", "empty", "providers-test");
    let (status, body) = fixture.call("GET", "/api/providers", None);
    assert_eq!(status, 200, "{body}");
    let value: Value = serde_json::from_str(&body).expect("json");
    assert_eq!(value["available"], false);
    assert_eq!(value["provider"], "");
    assert_eq!(value["lines"].as_array().map(Vec::len), Some(0));
}

#[test]
fn the_route_is_get_only() {
    let fixture = Fixture::start("agent-evolution-providers", "method", "providers-test");
    let (status, body) = fixture.call("POST", "/api/providers", Some(&serde_json::json!({})));
    assert_eq!(status, 405, "{body}");
}

#[test]
fn the_write_routes_refuse_a_get_and_a_missing_body() {
    let fixture = Fixture::with(
        "agent-evolution-providers",
        "write-shape",
        "providers-test",
        |options| {
            options.provider_admin = Some(Arc::new(FakeAdmin));
        },
    );
    let (status, body) = fixture.call("GET", "/api/providers/select", None);
    assert_eq!(status, 405, "{body}");
    let (status, body) = fixture.call("POST", "/api/providers/select", None);
    assert_eq!(status, 422, "{body}");
}

#[test]
fn select_and_key_return_the_write_shape_without_echoing_the_key() {
    let fixture = Fixture::with(
        "agent-evolution-providers",
        "write-key",
        "providers-test",
        |options| {
            options.provider_admin = Some(Arc::new(FakeAdmin));
        },
    );
    let (status, body) = fixture.call(
        "POST",
        "/api/providers/select",
        Some(&serde_json::json!({ "provider": "anthropic", "account": "work", "model": "claude" })),
    );
    assert_eq!(status, 200, "{body}");
    let value: Value = serde_json::from_str(&body).expect("json");
    assert_eq!(value["provider"], "anthropic");
    assert_eq!(value["account"], "work");
    assert_eq!(value["restartRequired"], true);

    let (status, body) = fixture.call(
        "POST",
        "/api/providers/key",
        Some(&serde_json::json!({
            "provider": "glm-coding-plan-key",
            "account": "work",
            "key": "sk-test-secret",
            "model": "glm-5"
        })),
    );
    assert_eq!(status, 200, "{body}");
    assert!(!body.contains("sk-test-secret"), "{body}");
}

#[test]
fn a_probe_is_a_post_that_reports_the_line_without_a_body_or_secret() {
    let fixture = Fixture::with(
        "agent-evolution-providers",
        "probe",
        "providers-test",
        |options| {
            options.provider_admin = Some(Arc::new(FakeAdmin));
        },
    );
    let (status, body) = fixture.call(
        "POST",
        "/api/providers/probe",
        Some(&serde_json::json!({"provider":"anthropic","account":"work","model":"claude"})),
    );
    assert_eq!(status, 200, "{body}");
    let value: Value = serde_json::from_str(&body).expect("json");
    assert_eq!(value["ok"], true);
    assert_eq!(value["provider"], "anthropic");
    assert_eq!(value["account"], "work");
    assert_eq!(value["status"], 200);
    assert_eq!(value["latencyMs"], 7);
    assert!(!body.to_ascii_lowercase().contains("token"), "{body}");
    let (status, body) = fixture.call("GET", "/api/providers/probe", None);
    assert_eq!(status, 405, "{body}");
}

#[test]
fn oauth_start_returns_a_pollable_handle_and_unknown_ids_are_404() {
    let fixture = Fixture::with(
        "agent-evolution-providers",
        "oauth",
        "providers-test",
        |options| {
            options.provider_admin = Some(Arc::new(FakeAdmin));
        },
    );
    let (status, body) = fixture.call(
        "POST",
        "/api/providers/oauth",
        Some(&serde_json::json!({ "provider": "anthropic" })),
    );
    assert_eq!(status, 202, "{body}");
    let start: Value = serde_json::from_str(&body).expect("json");
    let id = start["id"].as_str().expect("id");
    assert_eq!(id, "login-1");

    let (status, body) = fixture.call("GET", &format!("/api/providers/oauth/{id}"), None);
    assert_eq!(status, 200, "{body}");
    let value: Value = serde_json::from_str(&body).expect("json");
    assert_eq!(value["state"], "waiting");
    assert_eq!(value["url"], "https://example.test/authorize");
    assert_eq!(value["code"], "ABCD");

    let (status, body) = fixture.call("GET", "/api/providers/oauth/missing", None);
    assert_eq!(status, 404, "{body}");
}

#[test]
fn a_server_without_a_writer_answers_501_instead_of_pretending() {
    let fixture = Fixture::start("agent-evolution-providers", "no-admin", "providers-test");
    let (status, body) = fixture.call(
        "POST",
        "/api/providers/select",
        Some(&serde_json::json!({ "provider": "anthropic" })),
    );
    assert_eq!(status, 501, "{body}");
    assert!(body.contains("not_implemented"), "{body}");
}
