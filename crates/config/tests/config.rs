//! Behaviour tests for the config contract. They use only `std` temp files so
//! the crate stays dependency-free; each test owns a unique directory.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use agent_evolution_config::{
    Config, FSYNC_EVERY, FSYNC_TURN, MCP_TRANSPORT_HTTP, MCP_TRANSPORT_STDIO, SANDBOX_FULL_ACCESS,
    SANDBOX_WORKSPACE_WRITE,
};
use agent_evolution_core::ErrorKind;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "agent-evolution-config-test-{}-{tag}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        TempDir { path }
    }

    fn file(&self, name: &str, contents: &str) -> PathBuf {
        let path = self.path.join(name);
        fs::write(&path, contents).expect("write fixture");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn load(path: &Path) -> Config {
    Config::load(path).expect("config loads")
}

#[test]
fn store_fsync_defaults_to_turn_and_accepts_every() {
    // `turn` groups flushes and forces one per turn; `every` pays a device
    // flush per record. Absent means `turn`, because that is what the shipped
    // policy measures and what a config file that never heard of this key gets.
    let dir = TempDir::new("fsync");
    let absent = load(&dir.file("absent.json", "{}"));
    assert_eq!(absent.store.fsync, FSYNC_TURN);

    let every = load(&dir.file("every.json", r#"{"store":{"fsync":"every"}}"#));
    assert_eq!(every.store.fsync, FSYNC_EVERY);
    assert!(every.validate().is_ok());

    let bad = load(&dir.file("bad.json", r#"{"store":{"fsync":"sometimes"}}"#));
    let error = bad
        .validate()
        .expect_err("an unknown policy must be refused");
    assert!(
        error.message().contains("store.fsync"),
        "{}",
        error.message()
    );
}

#[test]
fn missing_file_is_defaults_not_an_error() {
    let dir = TempDir::new("missing");
    let config = load(&dir.path.join("does-not-exist.json"));
    assert_eq!(config.profile, "default");
    assert_eq!(config.sandbox, SANDBOX_WORKSPACE_WRITE);
    assert!(!config.data_dir.is_empty(), "default dataDir is populated");
    assert!(config
        .skills
        .roots
        .first()
        .is_some_and(|root| root.ends_with("skills")));
}

#[test]
fn a_null_document_keeps_the_defaults_like_go() {
    // Go's json.Unmarshal("null", &cfg) succeeds without touching cfg; a
    // "null" config is odd but must not be the one file that fails to load.
    let dir = TempDir::new("null");
    let path = dir.file("config.json", "null");
    let config = load(&path);
    assert_eq!(config.profile, "default");
    assert_eq!(config.sandbox, SANDBOX_WORKSPACE_WRITE);
}

#[test]
fn unknown_members_are_ignored_and_absent_nested_fields_keep_defaults() {
    let dir = TempDir::new("forward-compat");
    let path = dir.file(
        "config.json",
        r#"{
            "model": "gpt-test",
            "futureBlock": {"anything": [1, 2, 3]},
            "skills": {}
        }"#,
    );
    let config = load(&path);
    assert_eq!(config.model, "gpt-test");
    assert_eq!(config.sandbox, SANDBOX_WORKSPACE_WRITE);
    assert!(
        !config.skills.roots.is_empty(),
        "an empty skills object must keep the default roots, not erase them"
    );
}

#[test]
fn invalid_sandbox_is_a_typed_error_with_the_go_message() {
    let dir = TempDir::new("bad-sandbox");
    let path = dir.file("config.json", r#"{"sandbox": "yolo"}"#);
    let config = load(&path);
    let err = config.validate().expect_err("yolo must be refused");
    assert_eq!(err.kind(), ErrorKind::Invalid);
    assert_eq!(
        err.message(),
        "config: invalid sandbox mode \"yolo\" (want read-only|workspace-write|full-access)"
    );
}

#[test]
fn every_sandbox_mode_constant_validates() {
    let dir = TempDir::new("sandbox-modes");
    for mode in [
        agent_evolution_config::SANDBOX_READ_ONLY,
        SANDBOX_WORKSPACE_WRITE,
        SANDBOX_FULL_ACCESS,
    ] {
        let path = dir.file(
            &format!("{mode}.json"),
            &format!(r#"{{"sandbox":"{mode}"}}"#),
        );
        load(&path).validate().expect("documented mode is valid");
    }
}

#[test]
fn broken_mcp_entry_is_skipped_with_a_warning_and_the_rest_still_loads() {
    let dir = TempDir::new("mcp-broken");
    let path = dir.file(
        "config.json",
        r#"{
            "mcp": {
                "servers": [
                    {"name": "good", "command": ["npx", "server"]},
                    {"name": "typo", "env": ["A=B"]}
                ]
            }
        }"#,
    );
    let config = load(&path);
    let err = config
        .validate()
        .expect_err("a bad MCP entry is reported by Validate, not by Load");
    assert_eq!(err.kind(), ErrorKind::Invalid);
    let mcp_err = std::error::Error::source(&err)
        .and_then(|source| source.downcast_ref::<agent_evolution_config::MCPConfigError>())
        .expect("the error carries the typed MCPConfigError");
    assert_eq!(mcp_err.problems.len(), 1);
    assert!(mcp_err.problems[0].contains("mcp.servers[1] (\"typo\")"));
    let usable = config.usable_mcp_servers();
    assert_eq!(usable.len(), 1);
    assert_eq!(usable[0].name, "good");
    let warnings = config.warnings();
    assert_eq!(warnings.len(), 1);
    assert!(
        warnings[0].contains("mcp.servers[1] (\"typo\")"),
        "warning names the entry: {}",
        warnings[0]
    );
    assert!(
        warnings[0].contains("needs \"command\" (stdio) or \"url\" (http)"),
        "warning states the rule: {}",
        warnings[0]
    );
}

#[test]
fn duplicate_mcp_names_keep_the_first_declaration() {
    let dir = TempDir::new("mcp-duplicate");
    let path = dir.file(
        "config.json",
        r#"{
            "mcp": {"servers": [
                {"name": "same", "command": ["one"]},
                {"name": "same", "command": ["two"]}
            ]}
        }"#,
    );
    let config = load(&path);
    let usable = config.usable_mcp_servers();
    assert_eq!(usable.len(), 1);
    assert_eq!(usable[0].command, vec!["one".to_string()]);
    assert!(config.mcp_warnings()[0].contains("duplicate server name"));
}

#[test]
fn transport_is_inferred_from_command_or_url() {
    let mut server = agent_evolution_config::MCPServerConfig {
        name: "local".to_string(),
        command: vec!["server".to_string()],
        ..Default::default()
    };
    assert_eq!(server.effective_transport(), MCP_TRANSPORT_STDIO);
    server.command.clear();
    server.url = "https://example.invalid/mcp".to_string();
    assert_eq!(server.effective_transport(), MCP_TRANSPORT_HTTP);
    server.transport = MCP_TRANSPORT_STDIO.to_string();
    assert_eq!(
        server.effective_transport(),
        MCP_TRANSPORT_STDIO,
        "an explicit transport wins"
    );
}

#[test]
fn mcp_oauth_is_opt_in_and_rejects_plain_http_off_loopback() {
    let dir = TempDir::new("mcp-oauth");
    let good = dir.file(
        "good.json",
        r#"{
            "mcp": {"servers": [{
                "name": "remote",
                "url": "https://mcp.example.test/mcp",
                "oauth": {"clientId": "client", "scopes": ["mcp.read"]}
            }]}
        }"#,
    );
    let config = load(&good);
    config.validate().expect("explicit HTTPS OAuth is valid");
    let server = &config.mcp.servers[0];
    assert!(server.oauth.as_ref().expect("oauth").is_configured());

    let discovery = dir.file(
        "discovery.json",
        r#"{"mcp":{"servers":[{"name":"remote","url":"https://mcp.example.test/mcp","oauth":{}}]}}"#,
    );
    let config = load(&discovery);
    config
        .validate()
        .expect("an empty object requests discovery");
    assert!(!config.mcp.servers[0]
        .oauth
        .as_ref()
        .expect("oauth")
        .is_configured());

    let plain = dir.file(
        "plain.json",
        r#"{"mcp":{"servers":[{"name":"remote","url":"https://mcp.example.test/mcp","oauth":{"tokenUrl":"http://mcp.example.test/token"}}]}}"#,
    );
    let err = load(&plain)
        .validate()
        .expect_err("a token over plain HTTP is refused off loopback");
    assert!(format!("{err}").contains("oauth.tokenUrl must be HTTPS"));

    let stdio = dir.file(
        "stdio.json",
        r#"{"mcp":{"servers":[{"name":"local","command":["server"],"oauth":{}}]}}"#,
    );
    let err = load(&stdio)
        .validate()
        .expect_err("OAuth is an HTTP transport feature");
    assert!(format!("{err}").contains("only supported for transport"));
}

#[test]
fn empty_data_dir_falls_back_to_the_default() {
    let dir = TempDir::new("empty-data");
    let path = dir.file("config.json", r#"{"dataDir": ""}"#);
    let config = load(&path);
    assert!(!config.data_dir.is_empty());
}

#[test]
fn ensure_data_dir_creates_it_and_leaves_no_probe_behind() {
    let dir = TempDir::new("ensure-data");
    let data = dir.path.join("nested").join("data");
    let config = Config {
        data_dir: data.to_string_lossy().into_owned(),
        ..Config::defaults()
    };
    config.ensure_data_dir().expect("writable temp dir");
    assert!(data.is_dir());
    assert!(
        !data.join(".write-probe").exists(),
        "the write probe must be removed"
    );
}

#[test]
fn serialization_uses_the_go_json_names() {
    let config = Config::defaults();
    let value = serde_json::to_value(&config).expect("config serializes");
    let object = value.as_object().expect("object");
    for key in [
        "profile", "model", "dataDir", "sandbox", "debug", "mcp", "skills", "subagent",
    ] {
        assert!(object.contains_key(key), "missing key {key}");
    }
    assert!(!object.contains_key("data_dir"));
}

#[test]
fn ca_file_parses_from_config_json() {
    let dir = TempDir::new("ca-file");
    let path = dir.file(
        "config.json",
        r#"{"caFile": "/etc/agent-evolution/private-ca.pem"}"#,
    );
    let config = load(&path);
    assert_eq!(
        config.ca_file.as_deref(),
        Some("/etc/agent-evolution/private-ca.pem")
    );

    // The key round-trips under its Go/JSON name.
    let value = serde_json::to_value(&config).expect("config serializes");
    assert_eq!(value["caFile"], "/etc/agent-evolution/private-ca.pem");
}

#[test]
fn ca_file_is_omitted_from_json_when_absent() {
    let config = Config::defaults();
    assert!(config.ca_file.is_none());
    let value = serde_json::to_value(&config).expect("config serializes");
    let object = value.as_object().expect("object");
    assert!(
        !object.contains_key("caFile"),
        "an unset caFile must not serialize"
    );
}

#[test]
fn provider_parses_from_config_json_and_round_trips() {
    let dir = TempDir::new("provider");
    let path = dir.file("config.json", r#"{"provider": "anthropic"}"#);
    let config = load(&path);
    assert_eq!(config.provider, "anthropic");
    config.validate().expect("anthropic is a known dialect");

    let value = serde_json::to_value(&config).expect("config serializes");
    assert_eq!(value["provider"], "anthropic");
}

#[test]
fn an_unknown_provider_is_rejected_at_load_time() {
    let dir = TempDir::new("provider-typo");
    let path = dir.file("config.json", r#"{"provider": "anthropik"}"#);
    let config = load(&path);
    let error = config.validate().expect_err("a typo must not fall back");
    assert!(
        error.message().contains("invalid provider"),
        "unexpected error: {}",
        error.message()
    );
}

#[test]
fn an_absent_provider_keeps_the_environment_fallback() {
    let config = Config::defaults();
    assert!(config.provider.is_empty());
}

#[test]
fn duckduckgo_search_needs_no_endpoint_and_is_valid() {
    let dir = TempDir::new("search-ddg");
    let path = dir.file("config.json", r#"{"search": {"provider": "duckduckgo"}}"#);
    let config = load(&path);
    assert_eq!(config.search.provider, "duckduckgo");
    config
        .validate()
        .expect("the built-in provider needs no endpoint");

    // A bare, explicitly present section selects the built-in provider; an
    // absent section means the tool stays absent.
    let bare = load(&dir.file("bare.json", r#"{"search": {}}"#));
    assert_eq!(bare.search.provider, "duckduckgo");
    bare.validate().expect("a bare section is valid");
    assert!(!Config::defaults().search.provider.eq("duckduckgo"));

    let bing = load(&dir.file("bing.json", r#"{"search": {"provider": "bing"}}"#));
    assert_eq!(bing.search.provider, "bing");
    bing.validate()
        .expect("the Bing provider needs no endpoint");
}

#[test]
fn a_json_search_provider_without_an_endpoint_is_refused() {
    let dir = TempDir::new("search-json-no-endpoint");
    let path = dir.file("config.json", r#"{"search": {"provider": "json"}}"#);
    let config = load(&path);
    let error = config
        .validate()
        .expect_err("a JSON search needs an endpoint");
    assert!(
        error.message().contains("search.endpoint is empty"),
        "unexpected error: {}",
        error.message()
    );
}

#[test]
fn an_unknown_search_provider_is_refused() {
    let dir = TempDir::new("search-typo");
    let path = dir.file("config.json", r#"{"search": {"provider": "ddg-html"}}"#);
    let config = load(&path);
    let error = config.validate().expect_err("a typo must not fall back");
    assert!(
        error.message().contains("invalid search.provider"),
        "unexpected error: {}",
        error.message()
    );
}

// ---------------------------------------------------------------------------
// sandboxAccess.network
// ---------------------------------------------------------------------------

#[test]
fn sandbox_network_is_absent_by_default_and_reads_as_false() {
    // Absent must mean "no outbound sockets": the sandbox's own default is
    // `allow_net = false`, and a config file nobody edited must not widen it.
    let dir = TempDir::new("net-absent");
    let config = load(&dir.file("config.json", r#"{"profile": "default"}"#));
    assert!(
        config.sandbox_access.network.is_none(),
        "absent stays absent"
    );
    assert!(!config.sandbox_allow_net(), "absent reads as false");

    // And an untouched defaults() object is the same answer.
    assert!(!Config::defaults().sandbox_allow_net());
}

#[test]
fn explicit_false_is_kept_distinct_from_absent() {
    // The whole reason `network` is an Option in both the struct and the raw
    // form: an operator who wrote `false` must still be reported as having
    // written it, so the day a permissive default appears it does not win.
    let dir = TempDir::new("net-explicit-false");
    let path = dir.file(
        "config.json",
        r#"{"sandboxAccess": {"network": false, "read": ["/tmp"]}}"#,
    );
    let config = load(&path);
    assert_eq!(config.sandbox_access.network, Some(false));
    assert!(!config.sandbox_allow_net());
    // The sibling members are unaffected: one member's presence must not reset
    // the others.
    assert_eq!(config.sandbox_access.read, Some(vec!["/tmp".to_string()]));
    assert!(
        config.sandbox_access.write.is_none(),
        "write was not mentioned"
    );
}

#[test]
fn explicit_true_turns_the_network_on_and_round_trips() {
    let dir = TempDir::new("net-explicit-true");
    let path = dir.file("config.json", r#"{"sandboxAccess": {"network": true}}"#);
    let config = load(&path);
    assert_eq!(config.sandbox_access.network, Some(true));
    assert!(config.sandbox_allow_net());
    let value = serde_json::to_value(&config).expect("config serializes");
    assert_eq!(
        value["sandboxAccess"]["network"], true,
        "network must round-trip under its camelCase name"
    );
}

#[test]
fn an_absent_network_is_omitted_from_json() {
    let config = Config::defaults();
    let value = serde_json::to_value(&config).expect("config serializes");
    let object = value
        .get("sandboxAccess")
        .and_then(|access| access.as_object())
        .expect("sandboxAccess object");
    assert!(
        !object.contains_key("network"),
        "an unstated network must not serialize as a value: {value}"
    );
}

#[test]
fn an_explicitly_empty_sandbox_access_object_keeps_the_other_members_alone() {
    // Forward compatibility: `{"sandboxAccess": {}}` is what a fresh file has,
    // and it must not erase the path defaults or silently enable the network.
    let dir = TempDir::new("net-empty-object");
    let config = load(&dir.file("config.json", r#"{"sandboxAccess": {}}"#));
    assert!(config.sandbox_access.read.is_none());
    assert!(config.sandbox_access.write.is_none());
    assert!(config.sandbox_access.network.is_none());
    assert!(!config.sandbox_allow_net());
}

// ---------------------------------------------------------------------------
// subagent.maxActive
// ---------------------------------------------------------------------------

#[test]
fn subagent_max_active_defaults_to_zero_and_is_omitted_from_json() {
    // Zero is the package default (one child at a time, the Go oracle's serial
    // behaviour). It must not serialize, so an untouched file stays untouched.
    let config = Config::defaults();
    assert_eq!(config.subagent.max_active, 0);
    let value = serde_json::to_value(&config).expect("config serializes");
    let subagent = value
        .get("subagent")
        .and_then(|inner| inner.as_object())
        .expect("subagent object");
    assert!(
        !subagent.contains_key("maxActive"),
        "an unset maxActive must not serialize: {value}"
    );
}

#[test]
fn subagent_max_active_reads_from_json_and_round_trips() {
    let dir = TempDir::new("subagent-max-active");
    let path = dir.file("config.json", r#"{"subagent": {"maxActive": 4}}"#);
    let config = load(&path);
    assert_eq!(config.subagent.max_active, 4);
    let value = serde_json::to_value(&config).expect("config serializes");
    assert_eq!(
        value["subagent"]["maxActive"], 4,
        "maxActive must round-trip under its camelCase name"
    );
}

#[test]
fn a_negative_subagent_max_active_is_a_typed_error() {
    // A negative pool size has no meaning; refusing it at validate time beats
    // silently reading it as zero (which would mean "the package default").
    let dir = TempDir::new("subagent-max-active-negative");
    let path = dir.file("config.json", r#"{"subagent": {"maxActive": -1}}"#);
    let config = load(&path);
    let err = config
        .validate()
        .expect_err("negative maxActive must be refused");
    assert_eq!(err.kind(), ErrorKind::Invalid);
    assert!(
        err.message().contains("subagent.maxActive"),
        "message names the key: {}",
        err.message()
    );
    assert!(
        err.message().contains("negative"),
        "message says why: {}",
        err.message()
    );
}

/// A named backend is the operator saying "this child leaves the process". The
/// entry has to survive a write/read cycle with its arguments intact, or a
/// provider would be spawned with the wrong command line.
#[test]
fn subagent_providers_round_trip_with_their_arguments() {
    let dir = TempDir::new("subagent-providers");
    let path = dir.file(
        "config.json",
        r#"{
            "subagent": {
                "backend": "sandboxed",
                "providers": [
                    {"name": "sandboxed", "program": "agent-evolution", "args": ["subagent", "worker"], "timeoutSecs": 900}
                ]
            }
        }"#,
    );
    let cfg = load(&path);
    assert_eq!(cfg.subagent.backend, "sandboxed");
    assert_eq!(cfg.subagent.providers.len(), 1);
    let entry = &cfg.subagent.providers[0];
    assert_eq!(entry.name, "sandboxed");
    assert_eq!(entry.program, "agent-evolution");
    assert_eq!(
        entry.args,
        vec!["subagent".to_string(), "worker".to_string()]
    );
    assert_eq!(entry.timeout_secs, 900);

    // The names on disk are the Go-shaped ones, because that is what an operator
    // editing the file sees.
    let json = serde_json::to_value(&cfg).expect("serialises");
    let provider = &json["subagent"]["providers"][0];
    assert_eq!(provider["name"], "sandboxed");
    assert_eq!(provider["timeoutSecs"], 900);
}

#[test]
fn lsp_servers_are_parsed_and_a_missing_program_is_reported_not_registered() {
    let dir = TempDir::new("lsp");
    let command = std::env::current_exe()
        .expect("current exe")
        .to_string_lossy()
        .replace('\\', "\\\\");
    let path = dir.file(
        "config.json",
        &format!(
            r#"{{"lsp": {{"servers": [
                {{"name": "local", "language": "rust", "command": "{command}", "extensions": ["rs"]}},
                {{"name": "ghost", "language": "rust", "command": "agent-evolution-definitely-not-here", "extensions": ["rs"]}}
            ]}}}}"#
        ),
    );
    let cfg = load(&path);
    assert_eq!(cfg.lsp.servers.len(), 2);
    let usable = cfg.usable_lsp_servers();
    assert_eq!(usable.len(), 1, "{:?}", cfg.lsp_warnings());
    assert_eq!(usable[0].name, "local");
    let warnings = cfg.lsp_warnings();
    assert!(
        warnings.iter().any(|warning| warning.contains("ghost")),
        "{warnings:?}"
    );
}

/// A default backend that names nothing registered would route every child to a
/// name that no one answers. Refusing at load time means the operator finds out
/// before the first delegation, not after.
#[test]
fn a_default_backend_that_is_not_registered_is_refused() {
    let dir = TempDir::new("subagent-backend-missing");
    let path = dir.file("config.json", r#"{"subagent": {"backend": "ghost"}}"#);
    let cfg = load(&path);
    let err = cfg
        .validate()
        .expect_err("an unregistered default is a config error");
    assert!(
        err.message().contains("not in subagent.providers"),
        "{}",
        err.message()
    );
}

/// Two providers with one name make "which one ran my child" depend on
/// registration order, which is not a property anyone can debug.
#[test]
fn duplicate_provider_names_are_refused() {
    let dir = TempDir::new("subagent-providers-dup");
    let path = dir.file(
        "config.json",
        r#"{"subagent": {"providers": [
            {"name": "a", "program": "agent-evolution"},
            {"name": "a", "program": "other"}
        ]}}"#,
    );
    let cfg = load(&path);
    let err = cfg
        .validate()
        .expect_err("a duplicate name is a config error");
    assert!(err.message().contains("twice"), "{}", err.message());
}

/// An entry with a name but no program is a typo that would otherwise read as
/// "configured" while nothing is.
#[test]
fn a_provider_without_a_program_is_refused() {
    let dir = TempDir::new("subagent-providers-empty");
    let path = dir.file(
        "config.json",
        r#"{"subagent": {"providers": [{"name": "a"}]}}"#,
    );
    let cfg = load(&path);
    let err = cfg
        .validate()
        .expect_err("a nameless program is a config error");
    assert!(
        err.message().contains("name and program"),
        "{}",
        err.message()
    );
}

/// Absent providers and an absent default mean the in-process path, and neither
/// is written back into a config file that did not have them.
#[test]
fn no_providers_configured_stays_off_the_disk() {
    let dir = TempDir::new("subagent-providers-absent");
    let path = dir.file("config.json", r#"{"model": "m"}"#);
    let cfg = load(&path);
    assert!(cfg.subagent.providers.is_empty());
    assert_eq!(cfg.subagent.backend, "");
    let json = serde_json::to_value(&cfg).expect("serialises");
    assert!(
        json["subagent"].get("providers").is_none(),
        "an unset list must not be written back: {json}"
    );
    assert!(json["subagent"].get("backend").is_none());
}

// ---------------------------------------------------------------------------
// web resident-host capacity
// ---------------------------------------------------------------------------

#[test]
fn web_capacity_defaults_are_bounded_but_generous() {
    let config = Config::defaults();
    assert_eq!(config.web.max_resident_sessions, 64);
    assert_eq!(config.web.resident_idle_secs, 1800);
    let value = serde_json::to_value(&config).expect("config serializes");
    assert_eq!(value["web"]["maxResidentSessions"], 64);
    assert_eq!(value["web"]["residentIdleSecs"], 1800);
}

/// Zero is the documented "no limit" value, not a typo: a desktop operator
/// may want every session warm. The loader must preserve it rather than
/// treating it as absent and restoring the default.
#[test]
fn web_capacity_zero_means_unbounded_not_default() {
    let dir = TempDir::new("web-zero");
    let path = dir.file(
        "config.json",
        r#"{"web": {"maxResidentSessions": 0, "residentIdleSecs": 60}}"#,
    );
    let config = load(&path);
    assert_eq!(config.web.max_resident_sessions, 0);
    assert_eq!(config.web.resident_idle_secs, 60);
    let value = serde_json::to_value(&config).expect("config serializes");
    assert_eq!(value["web"]["maxResidentSessions"], 0);
}

/// An old config with no `web` object, and an explicitly empty one, both keep
/// the bounded defaults. Forward compatibility is a stated promise of this
/// loader; a new section must not change what an untouched file does.
#[test]
fn an_absent_or_empty_web_object_keeps_the_defaults() {
    let dir = TempDir::new("web-absent");
    let path = dir.file("config.json", r#"{"model": "m"}"#);
    let config = load(&path);
    assert_eq!(config.web.max_resident_sessions, 64);
    assert_eq!(config.web.resident_idle_secs, 1800);

    let path = dir.file("config.json", r#"{"web": {}}"#);
    let config = load(&path);
    assert_eq!(config.web.max_resident_sessions, 64);
    assert_eq!(config.web.resident_idle_secs, 1800);
}
#[test]
fn a_cache_declaration_is_read_and_the_trim_is_off_by_default() {
    let dir = TempDir::new("cache-section");
    let path = dir.file(
        "config.json",
        r#"{"cache":{"providers":[{"host":"gateway.example.com","mode":"explicit","scope":"account","ttlMs":300000,"staticPrefix":true,"allowsHistoryRewrite":true}],"prune":{"enabled":true,"keepRecent":2,"maxOutputBytes":1024}}}"#,
    );
    let config = load(&path);
    config
        .validate()
        .expect("a well-formed declaration is valid");
    let decl = &config.cache.providers[0];
    assert_eq!(decl.host, "gateway.example.com");
    assert_eq!(decl.mode, agent_evolution_config::CACHE_MODE_EXPLICIT);
    assert_eq!(decl.ttl_ms, Some(300_000));
    assert!(decl.allows_history_rewrite);
    assert!(config.cache.prune.enabled);
    assert_eq!(config.cache.prune.keep_recent, 2);

    // No section at all: a trim nobody asked for must stay off, and the policy
    // lookup keeps using the built-in table.
    let plain = load(&dir.file("plain.json", "{}"));
    assert!(plain.cache.providers.is_empty());
    assert!(!plain.cache.prune.enabled);
    assert_eq!(plain.cache.prune.max_output_bytes, 2048);
}

#[test]
fn a_cache_declaration_typo_is_refused_instead_of_silently_downgraded() {
    let dir = TempDir::new("cache-typo");
    let path = dir.file(
        "config.json",
        r#"{"cache":{"providers":[{"host":"gateway.example.com","mode":"auto"}]}}"#,
    );
    let err = load(&path).validate().expect_err("auto is not a mode");
    assert_eq!(err.kind(), ErrorKind::Invalid);
    assert!(
        err.message()
            .contains("not one of automatic|explicit|unknown"),
        "{}",
        err.message()
    );
}

#[test]
fn two_declarations_for_one_host_and_a_zero_byte_cap_are_both_refused() {
    let dir = TempDir::new("cache-dupes");
    let twice = dir.file(
        "twice.json",
        r#"{"cache":{"providers":[{"host":"a.example"},{"host":"A.Example"}]}}"#,
    );
    let err = load(&twice).validate().expect_err("one host, one row");
    assert!(err.message().contains("twice"), "{}", err.message());

    let zero = dir.file(
        "zero.json",
        r#"{"cache":{"prune":{"enabled":true,"maxOutputBytes":0}}}"#,
    );
    let err = load(&zero)
        .validate()
        .expect_err("a zero cap trims nothing");
    assert!(
        err.message().contains("maxOutputBytes"),
        "{}",
        err.message()
    );
}

#[test]
fn a_subscription_preset_fills_its_public_client_and_endpoints() {
    let dir = TempDir::new("oauth-preset");
    let anthropic = load(&dir.file("anthropic.json", r#"{"oauth":{"preset":"anthropic"}}"#));
    anthropic.validate().expect("anthropic preset is complete");
    assert!(anthropic.oauth.is_configured());
    let a = anthropic.oauth.resolved();
    assert_eq!(a.preset, "anthropic");
    assert_eq!(a.token_url, "https://platform.claude.com/v1/oauth/token");
    assert_eq!(a.client_id, "9d1c250a-e61b-44d9-88ed-5944d1962f5e");
    assert_eq!(a.token_style, "json");
    assert!(a.authorize_url.contains("claude.ai/oauth/authorize"));

    let codex = load(&dir.file("codex.json", r#"{"oauth":{"preset":"openai-codex"}}"#));
    codex.validate().expect("codex preset is complete");
    let c = codex.oauth.resolved();
    assert_eq!(c.client_id, "app_EMoamEEZ73f0CkXaXp7hrann");
    assert_eq!(c.authorize_url, "https://auth.openai.com/oauth/authorize");
    assert_eq!(
        c.device_token_url,
        "https://auth.openai.com/api/accounts/deviceauth/token"
    );

    let openrouter = load(&dir.file("openrouter.json", r#"{"oauth":{"preset":"openrouter"}}"#));
    openrouter
        .validate()
        .expect("openrouter needs no client id");
    assert_eq!(
        openrouter.oauth.resolved().token_url,
        "https://openrouter.ai/api/v1/auth/keys"
    );

    let copilot = load(&dir.file("copilot.json", r#"{"oauth":{"preset":"github-copilot"}}"#));
    copilot.validate().expect("copilot preset is complete");
    let p = copilot.oauth.resolved();
    assert_eq!(p.client_id, "Iv1.b507a08c87ecfe98");
    assert_eq!(
        p.device_authorization_url,
        "https://github.com/login/device/code"
    );
    assert_eq!(p.token_url, "https://github.com/login/oauth/access_token");
    assert_eq!(
        p.copilot_token_url,
        "https://api.github.com/copilot_internal/v2/token"
    );
    assert_eq!(p.scope, "read:user");

    let workbuddy = load(&dir.file(
        "workbuddy.json",
        r#"{"oauth":{"preset":"workbuddy","region":"cn"}}"#,
    ));
    workbuddy
        .validate()
        .expect("workbuddy needs neither a client id nor a token url");
    let w = workbuddy.oauth.resolved();
    assert_eq!(w.preset, "workbuddy");
    assert_eq!(w.region, "cn");

    let relayone = load(&dir.file("relayone.json", r#"{"oauth":{"preset":"relayone"}}"#));
    relayone
        .validate()
        .expect("an API-key preset needs no oauth endpoints");
    assert_eq!(relayone.oauth.resolved().preset, "relayone");

    let minimax = load(&dir.file("minimax.json", r#"{"oauth":{"preset":"minimax-code"}}"#));
    minimax
        .validate()
        .expect("MiniMax Code has a public device client");
    let m = minimax.oauth.resolved();
    assert_eq!(m.preset, "minimax-code");
    assert_eq!(m.client_id, "mcode-public");
    assert_eq!(m.audience, "agent-backend");
    assert_eq!(
        m.device_authorization_url,
        "https://account.minimax.cn/oauth2/device/code"
    );
    assert_eq!(m.token_url, "https://account.minimax.cn/oauth2/token");

    let glm = load(&dir.file(
        "glm.json",
        r#"{"provider":"glm-coding-plan","oauth":{"preset":"glm-coding-plan"}}"#,
    ));
    glm.validate()
        .expect("GLM Coding Plan uses its own browser flow");
    let g = glm.oauth.resolved();
    assert_eq!(g.preset, "glm-coding-plan");
    assert_eq!(g.region, "cn");

    let glm_key = load(&dir.file(
        "glm-key.json",
        r#"{"provider":"glm-coding-plan-key","oauth":{"preset":"glm-coding-plan-key"}}"#,
    ));
    glm_key
        .validate()
        .expect("the Coding Plan key variant needs no oauth endpoints");
    assert_eq!(glm_key.oauth.resolved().preset, "glm-coding-plan-key");

    for (alias, canonical) in [
        ("qwen-token-plan", "qianwen-token-plan"),
        ("bailian-token-plan", "alibaba-token-plan"),
        ("ark", "volcengine-ark"),
        ("step-plan", "step-code"),
    ] {
        let cfg = load(&dir.file(
            &format!("{alias}.json"),
            &format!(r#"{{"oauth":{{"preset":"{alias}"}}}}"#),
        ));
        cfg.validate().expect("API-key alias is valid");
        assert_eq!(cfg.oauth.resolved().preset, canonical);
    }

    // Every static-key line must be selectable through both `provider` and
    // `oauth.preset`; neither spelling needs an OAuth client registration.
    for id in [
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
        let cfg = load(&dir.file(
            &format!("{id}.json"),
            &format!(r#"{{"provider":"{id}","oauth":{{"preset":"{id}"}}}}"#),
        ));
        cfg.validate().expect("API-key line is a valid provider");
        assert_eq!(cfg.oauth.resolved().preset, id);
    }

    let typo = load(&dir.file("typo.json", r#"{"oauth":{"preset":"claude-code"}}"#));
    let err = typo
        .validate()
        .expect_err("unknown preset is a config error");
    assert!(err.message().contains("oauth.preset"), "{}", err.message());
}

#[test]
fn base_url_reads_from_config_json_and_round_trips() {
    let dir = TempDir::new("base-url");
    let cfg = load(&dir.file("config.json", r#"{"baseUrl":"https://gateway.example/v1"}"#));
    assert_eq!(cfg.base_url, "https://gateway.example/v1");
}

#[test]
fn oauth_is_off_until_a_client_id_is_present() {
    let dir = TempDir::new("oauth-default");
    let plain = load(&dir.file("plain.json", "{}"));
    assert!(!plain.oauth.is_configured());
    plain.validate().expect("empty oauth is valid");

    let valid = load(&dir.file(
        "valid.json",
        r#"{"oauth":{"clientId":"client-1","tokenUrl":"https://id.example/token","deviceAuthorizationUrl":"https://id.example/device","scope":"read write","tokenFile":"auth/token.json"}}"#,
    ));
    valid.validate().expect("a complete device client is valid");
    assert!(valid.oauth.is_configured());
    assert_eq!(valid.oauth.scope, "read write");
}

#[test]
fn a_built_in_account_is_a_short_path_safe_name_and_excludes_an_explicit_file() {
    let dir = TempDir::new("oauth-account");
    let named = load(&dir.file(
        "named.json",
        r#"{"oauth":{"preset":"anthropic","account":"work_1"}}"#,
    ));
    named.validate().expect("a safe account name is valid");
    assert_eq!(named.oauth.account, "work_1");

    let long = "x".repeat(33);
    for account in ["a/b", "../escape", "with space", "中文", long.as_str()] {
        let raw = format!(
            r#"{{"oauth":{{"preset":"anthropic","account":{}}}}}"#,
            serde_json::to_string(account).unwrap()
        );
        let cfg = load(&dir.file("bad.json", &raw));
        let error = cfg.validate().expect_err("bad account must be refused");
        assert!(
            error.to_string().contains("oauth.account"),
            "{account}: {error}"
        );
    }

    let combined = load(&dir.file(
        "combined.json",
        r#"{"oauth":{"preset":"anthropic","account":"work","tokenFile":"one.json"}}"#,
    ));
    let error = combined
        .validate()
        .expect_err("an explicit token file is one account");
    assert!(error.to_string().contains("tokenFile"), "{error}");

    let custom = load(&dir.file(
        "custom.json",
        r#"{"oauth":{"clientId":"c","tokenUrl":"https://example.test/token","account":"work"}}"#,
    ));
    let error = custom
        .validate()
        .expect_err("a custom oauth registration has no line to name an account in");
    assert!(error.to_string().contains("built-in"), "{error}");

    assert!(agent_evolution_config::valid_account_name("Work-2"));
    assert!(!agent_evolution_config::valid_account_name(""));
    assert!(!agent_evolution_config::valid_account_name("工作"));
}

#[test]
fn oauth_refuses_a_partial_client_and_plain_http_off_loopback() {
    let dir = TempDir::new("oauth-partial");
    let no_client = load(&dir.file(
        "no-client.json",
        r#"{"oauth":{"tokenUrl":"https://id.example/token","deviceAuthorizationUrl":"https://id.example/device"}}"#,
    ));
    let err = no_client.validate().expect_err("client id is required");
    assert!(err.message().contains("clientId"), "{}", err.message());

    let plain_http = load(&dir.file(
        "http.json",
        r#"{"oauth":{"clientId":"client-1","tokenUrl":"http://id.example/token","deviceAuthorizationUrl":"http://id.example/device"}}"#,
    ));
    let err = plain_http.validate().expect_err("token over HTTP leaks");
    assert!(err.message().contains("HTTPS"), "{}", err.message());

    let no_flow = load(&dir.file(
        "no-flow.json",
        r#"{"oauth":{"clientId":"client-1","tokenUrl":"https://id.example/token"}}"#,
    ));
    let err = no_flow.validate().expect_err("one flow is required");
    assert!(
        err.message().contains("deviceAuthorizationUrl"),
        "{}",
        err.message()
    );
}

#[test]
fn verify_after_edit_is_opt_in_and_validates_its_group() {
    let dir = TempDir::new("verify");
    let default = load(&dir.file("default.json", "{}"));
    assert!(!default.verify.after_edit);
    assert_eq!(default.verify.only, "test");

    let enabled = load(&dir.file(
        "enabled.json",
        r#"{"verify":{"afterEdit":true,"only":"lint"}}"#,
    ));
    assert!(enabled.verify.after_edit);
    assert_eq!(enabled.verify.only, "lint");
    assert!(enabled.validate().is_ok());

    let bad = load(&dir.file(
        "bad.json",
        r#"{"verify":{"afterEdit":true,"only":"deploy"}}"#,
    ));
    let err = bad.validate().expect_err("unknown verify group");
    assert!(err.message().contains("verify.only"), "{}", err.message());
}

#[test]
fn memory_embedding_is_opt_in_and_requires_both_halves() {
    let dir = TempDir::new("memory-embedding");
    let absent = load(&dir.file("absent.json", "{}"));
    assert!(!absent.memory.embedding.is_enabled());
    assert!(absent.validate().is_ok());

    let enabled = load(&dir.file(
        "enabled.json",
        r#"{"memory":{"embedding":{
            "endpoint":"https://api.example/v1/embeddings",
            "model":"text-embedding-test",
            "apiKeyEnv":"MEMORY_KEY",
            "timeoutSecs":5,
            "maxEntries":16
        }}}"#,
    ));
    assert!(enabled.memory.embedding.is_enabled());
    assert_eq!(enabled.memory.embedding.timeout_secs, 5);
    assert_eq!(enabled.memory.embedding.max_entries, 16);
    assert!(enabled.validate().is_ok());
    let json = serde_json::to_value(&enabled).expect("serialises");
    let embedding = &json["memory"]["embedding"];
    assert_eq!(embedding["apiKeyEnv"], "MEMORY_KEY");
    assert_eq!(embedding["timeoutSecs"], 5);
    assert_eq!(embedding["maxEntries"], 16);

    let half = load(&dir.file(
        "half.json",
        r#"{"memory":{"embedding":{"endpoint":"https://api.example/v1/embeddings"}}}"#,
    ));
    let error = half
        .validate()
        .expect_err("an endpoint without a model is a typo");
    assert!(
        error.message().contains("memory.embedding"),
        "{}",
        error.message()
    );
}

#[test]
fn fallback_routes_are_ordered_named_and_validated() {
    let dir = TempDir::new("fallback");
    let good = load(&dir.file(
        "good.json",
        r#"{"fallback":[
            {"name":"backup","provider":"anthropic","model":"claude-x","baseUrl":"https://api.example/v1","apiKeyEnv":"BACKUP_KEY"}
        ]}"#,
    ));
    assert_eq!(good.fallback.len(), 1);
    assert_eq!(good.fallback[0].name, "backup");
    assert!(good.validate().is_ok());

    let unnamed = load(&dir.file("unnamed.json", r#"{"fallback":[{"name":""}]}"#));
    let err = unnamed.validate().expect_err("a route needs a name");
    assert!(err.message().contains("name"), "{}", err.message());

    let duplicate = load(&dir.file(
        "duplicate.json",
        r#"{"fallback":[{"name":"a"},{"name":"A"}]}"#,
    ));
    let err = duplicate.validate().expect_err("names must be unique");
    assert!(err.message().contains("twice"), "{}", err.message());

    let plain_http = load(&dir.file(
        "http.json",
        r#"{"fallback":[{"name":"a","baseUrl":"http://api.example/v1"}]}"#,
    ));
    let err = plain_http
        .validate()
        .expect_err("a key must not travel over plain HTTP");
    assert!(err.message().contains("https"), "{}", err.message());
}

#[test]
fn model_defaults_round_trip_and_match_exactly() {
    let dir = TempDir::new("model-defaults");
    let path = dir.file(
        "config.json",
        r#"{
            "modelDefaults": [
                {"model": "alpha", "temperature": 0.4, "topP": 0.9, "maxOutputTokens": 4096, "reasoningEffort": "high"},
                {"model": "beta", "temperature": 1.0}
            ]
        }"#,
    );
    let config = load(&path);
    config.validate().expect("saved defaults are valid");

    let alpha = config.model_defaults_for("alpha").expect("alpha row");
    assert_eq!(alpha.temperature, Some(0.4));
    assert_eq!(alpha.top_p, Some(0.9));
    assert_eq!(alpha.max_output_tokens, 4096);
    assert_eq!(alpha.reasoning_effort, "high");
    assert!(config.model_defaults_for("alp").is_none());
    assert_eq!(config.max_output_tokens_for("alpha"), 4096);
    assert_eq!(config.max_output_tokens_for("missing"), 0);

    let encoded = serde_json::to_value(&config).expect("encode");
    assert_eq!(encoded["modelDefaults"][0]["topP"], 0.9);
    assert_eq!(encoded["modelDefaults"][1]["temperature"], 1.0);
}

#[test]
fn an_out_of_range_model_default_is_refused() {
    let dir = TempDir::new("bad-model-defaults");
    let path = dir.file(
        "config.json",
        r#"{"modelDefaults":[{"model":"alpha","temperature":3.0}]}"#,
    );
    let error = load(&path)
        .validate()
        .expect_err("temperature 3 is invalid");
    assert!(
        error.message().contains("temperature"),
        "{}",
        error.message()
    );

    let path = dir.file(
        "duplicate.json",
        r#"{"modelDefaults":[{"model":"alpha"},{"model":"alpha","topP":0.5}]}"#,
    );
    let error = load(&path).validate().expect_err("duplicates are invalid");
    assert!(error.message().contains("twice"), "{}", error.message());
}
