//! The workbench routes: what a pack may claim, and what a switch may not do.
//!
//! Two promises are worth a test of their own. The catalog is a description of
//! capability, so it must never carry the prompt body (a page load is not a
//! publication). And a switch is a log row, so it must be idempotent, refused
//! while a turn is running, and folded by the reader that answers `GET detail`.
//!
//! The packs here are literals rather than files: `agent-evolution-server` may not depend
//! on the crate that reads them, which is exactly why `Options` carries the
//! catalog in from the CLI. A test that read real packs would be testing the
//! wrong crate.

use agent_evolution_core::{Event, EventType};
use agent_evolution_server::api::Options;
use agent_evolution_server::{Server, TurnContext, TurnRunner};
use serde_json::{json, Value};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

struct TempGuard(PathBuf);

impl Drop for TempGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

fn unique_dir(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "agent-evolution-workbench-route-{}-{}-{}",
        label,
        std::process::id(),
        NEXT_DIR.fetch_add(1, Ordering::Relaxed)
    ))
}

fn pack(slug: &str, dock: &str, deny: &[&str]) -> agent_evolution_protocol::WorkbenchInfo {
    agent_evolution_protocol::WorkbenchInfo {
        slug: slug.to_string(),
        name: slug.to_string(),
        description: format!("the {slug} pack"),
        emoji: "*".to_string(),
        dock: dock.to_string(),
        tabs: vec!["files".to_string()],
        tools: vec!["*".to_string()],
        deny: deny.iter().map(|name| name.to_string()).collect(),
        skills: Vec::new(),
        experts: Vec::new(),
        model: None,
        builtin: true,
        path: format!("workbenches/{slug}/WORKBENCH.md"),
    }
}

fn catalog() -> Vec<agent_evolution_protocol::WorkbenchInfo> {
    vec![
        pack("general", "none", &[]),
        pack("chat", "none", &[]),
        pack("coding", "files", &[]),
        pack("writing", "manuscript", &["shell", "worktree"]),
    ]
}

/// A runner that holds a turn open until released, so the switch route has a
/// live turn to refuse.
struct HoldRunner {
    stop: Arc<AtomicBool>,
    /// Filled in once the fixture has bound: the runner writes its own `turn/end`
    /// (the server never writes one for it), and it needs the server to do that.
    server: Arc<Mutex<Option<Server>>>,
}

impl TurnRunner for HoldRunner {
    fn run_turn(
        &self,
        context: &TurnContext,
        session: &str,
        _text: &str,
    ) -> agent_evolution_core::Result<()> {
        while !self.stop.load(Ordering::Relaxed) && !context.cancel.is_cancelled() {
            thread::sleep(Duration::from_millis(5));
        }
        let guard = self.server.lock().expect("server slot");
        if let Some(server) = guard.as_ref() {
            let mut end = Event::new(
                session,
                EventType::TURN_END,
                Some(json!({ "reason": "completed", "steps": 0 })),
            );
            end.turn = 1;
            let _ = server.append_event(session, &end);
        }
        Ok(())
    }

    fn cancel(&self) -> agent_evolution_core::Result<()> {
        Ok(())
    }
}

struct Fixture {
    addr: String,
    token: String,
    server: Server,
    workspace: PathBuf,
    _temp: TempGuard,
}

impl Fixture {
    fn start(_label: &str, options: Options) -> Self {
        let data_dir = options.data_dir.clone();
        let workspace = data_dir.join("workspace");
        fs::create_dir_all(&workspace).expect("workspace");
        fs::write(workspace.join("README.md"), "# demo\n").expect("readme");
        let server = Server::new(options).expect("start server");
        let worker = server.clone();
        thread::spawn(move || {
            let _ = worker.listen_and_serve();
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        let addr = loop {
            if let Some(addr) = server.addr() {
                break addr;
            }
            assert!(Instant::now() < deadline, "server did not bind");
            thread::sleep(Duration::from_millis(2));
        };
        Self {
            addr,
            token: server.token().to_string(),
            server,
            workspace,
            _temp: TempGuard(data_dir),
        }
    }

    fn serving(label: &str) -> Self {
        Self::start(label, offered(unique_dir(label)))
    }

    fn api(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        extra: &[(&str, &str)],
    ) -> (u16, Value) {
        let bearer = format!("Bearer {}", self.token);
        let origin = format!("http://{}", self.addr);
        let mut request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nX-Agent-Evolution-Protocol: 1\r\nOrigin: {origin}\r\nAuthorization: {bearer}\r\n",
            self.addr
        );
        for (key, value) in extra {
            request.push_str(&format!("{key}: {value}\r\n"));
        }
        let bytes = body.map(|value| serde_json::to_vec(value).expect("encode body"));
        if let Some(bytes) = &bytes {
            request.push_str("Content-Type: application/json; charset=utf-8\r\n");
            request.push_str(&format!("Content-Length: {}\r\n", bytes.len()));
        }
        request.push_str("\r\n");
        let mut stream = TcpStream::connect(&self.addr).expect("connect");
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        stream.write_all(request.as_bytes()).expect("write request");
        if let Some(bytes) = &bytes {
            stream.write_all(bytes).expect("write body");
        }
        let mut response = Vec::new();
        stream.read_to_end(&mut response).expect("read response");
        let split = response
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .expect("header terminator");
        let head = std::str::from_utf8(&response[..split]).expect("utf8 head");
        let status = head
            .split("\r\n")
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse().ok())
            .expect("status");
        let body = &response[split + 4..];
        let value = if body.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(body).unwrap_or(Value::Null)
        };
        (status, value)
    }

    fn create(&self, workbench: Option<&str>) -> (u16, Value) {
        self.create_with(workbench, None)
    }

    fn create_with(&self, workbench: Option<&str>, approve: Option<&str>) -> (u16, Value) {
        let mut body = json!({ "workspace": self.workspace.to_string_lossy() });
        if let Some(slug) = workbench {
            body["workbench"] = json!(slug);
        }
        if let Some(mode) = approve {
            body["approve"] = json!(mode);
        }
        self.api("POST", "/api/sessions", Some(&body), &[])
    }

    fn switch(&self, session: &str, slug: &str, key: &str) -> (u16, Value) {
        self.api(
            "POST",
            &format!("/api/sessions/{session}/workbench"),
            Some(&json!({ "workbench": slug })),
            &[("Idempotency-Key", key)],
        )
    }

    fn detail(&self, session: &str) -> Value {
        let (status, value) = self.api("GET", &format!("/api/sessions/{session}"), None, &[]);
        assert_eq!(status, 200, "detail: {value}");
        value
    }

    fn rows(&self, session: &str) -> Vec<Value> {
        fs::read_to_string(self.server.path(session))
            .expect("session log")
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).expect("log row"))
            .collect()
    }

    fn wait_idle(&self, session: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let detail = self.detail(session);
            if detail["status"] != "running" {
                return;
            }
            assert!(Instant::now() < deadline, "turn never finished");
            thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.server.shutdown();
    }
}

fn offered(data_dir: PathBuf) -> Options {
    Options {
        addr: "127.0.0.1:0".to_string(),
        data_dir,
        version: "workbench-route-test".to_string(),
        poll_interval: Duration::from_millis(2),
        delta_interval: Duration::from_millis(2),
        workspace_write: true,
        workbenches: catalog(),
        default_workbench: "general".to_string(),
        approvals: vec!["never".into(), "web".into(), "always".into()],
        default_approve: "web".to_string(),
        ..Options::default()
    }
}

#[test]
fn the_catalog_describes_packs_and_never_publishes_their_prompts() {
    let fixture = Fixture::serving("catalog");
    let (status, value) = fixture.api("GET", "/api/workbenches", None, &[]);
    assert_eq!(status, 200, "catalog: {value}");
    let packs = value["workbenches"].as_array().expect("array");
    let slugs: Vec<&str> = packs
        .iter()
        .map(|pack| pack["slug"].as_str().expect("slug"))
        .collect();
    assert_eq!(slugs, vec!["general", "chat", "coding", "writing"]);
    for pack in packs {
        assert!(pack.get("prompt").is_none(), "prompt leaked: {pack}");
        assert!(pack.get("body").is_none(), "body leaked: {pack}");
        assert_eq!(pack["builtin"], true);
    }
    let writing = &packs[3];
    assert_eq!(writing["dock"], "manuscript");
    assert_eq!(writing["deny"], json!(["shell", "worktree"]));
    assert!(
        writing.get("model").is_none(),
        "an unnamed model must be absent"
    );

    assert!(fixture
        .api("GET", "/api/workbenches", None, &[])
        .1
        .get("approvals")
        .is_some());
    let (_, catalog) = fixture.api("GET", "/api/workbenches", None, &[]);
    assert_eq!(catalog["approvals"], json!(["never", "web", "always"]));
    assert_eq!(catalog["defaultApprove"], "web");

    let (status, _) = fixture.api("POST", "/api/workbenches", Some(&json!({})), &[]);
    assert_eq!(status, 405, "the catalog is a read");
}

#[test]
fn a_server_that_was_given_no_packs_refuses_every_named_slug() {
    // The default is empty on purpose: a caller that forgot to wire the catalog
    // must not silently run every session under an unrestricted pack.
    let fixture = Fixture::start(
        "empty",
        Options {
            addr: "127.0.0.1:0".to_string(),
            data_dir: unique_dir("empty"),
            version: "workbench-route-test".to_string(),
            workspace_write: true,
            ..Options::default()
        },
    );
    let (status, value) = fixture.api("GET", "/api/workbenches", None, &[]);
    assert_eq!(status, 200);
    assert_eq!(value["workbenches"], json!([]));

    let (status, value) = fixture.create(Some("general"));
    assert_eq!(status, 400, "named slug on an empty catalog: {value}");
    assert_eq!(value["error"]["details"]["known"], json!([]));

    // Omitting the field is still allowed, and records nothing: absence is not
    // "general", and a reader must not invent a default.
    let (status, value) = fixture.create(None);
    assert_eq!(status, 201, "create: {value}");
    let session = value["session"]["id"].as_str().expect("id");
    assert!(fixture.detail(session).get("workbench").is_none());
    assert!(fixture.detail(session).get("approve").is_none());
}

#[test]
fn an_unknown_pack_at_create_names_the_slugs_it_does_offer() {
    let fixture = Fixture::serving("unknown-create");
    let (status, value) = fixture.create(Some("nope"));
    assert_eq!(status, 400, "unknown pack: {value}");
    assert_eq!(value["error"]["message"], "unknown workbench");
    assert_eq!(
        value["error"]["details"]["known"],
        json!(["general", "chat", "coding", "writing"])
    );
    assert_eq!(value["error"]["details"]["workbench"], "nope");
}

#[test]
fn create_records_the_pack_and_omitting_it_uses_the_server_default() {
    let fixture = Fixture::serving("create");
    let (status, value) = fixture.create(Some("writing"));
    assert_eq!(status, 201, "create: {value}");
    let session = value["session"]["id"].as_str().expect("id").to_string();
    assert_eq!(fixture.detail(&session)["workbench"], "writing");
    let start = fixture.rows(&session)[0].clone();
    assert_eq!(start["type"], "session/start");
    assert_eq!(start["payload"]["workbench"], "writing");

    let (status, value) = fixture.create(None);
    assert_eq!(status, 201, "create: {value}");
    let plain = value["session"]["id"].as_str().expect("id").to_string();
    assert_eq!(fixture.detail(&plain)["workbench"], "general");
}

#[test]
fn create_records_a_narrower_approval_mode_and_refuses_a_wider_one() {
    let fixture = Fixture::serving("create-approve");

    let (status, value) = fixture.create_with(Some("general"), Some("never"));
    assert_eq!(status, 201, "narrower mode: {value}");
    let session = value["session"]["id"].as_str().expect("id").to_string();
    assert_eq!(fixture.detail(&session)["approve"], "never");
    let start = fixture.rows(&session)[0].clone();
    assert_eq!(start["payload"]["approve"], "never");

    // Omitting the field records the process default, not an empty one.
    let (status, value) = fixture.create_with(Some("general"), None);
    assert_eq!(status, 201, "default mode: {value}");
    let plain = value["session"]["id"].as_str().expect("id").to_string();
    assert_eq!(fixture.detail(&plain)["approve"], "web");
    assert_eq!(fixture.rows(&plain)[0]["payload"]["approve"], "web");

    let (status, value) = fixture.create_with(Some("general"), Some("always"));
    assert_eq!(status, 201, "an exposed wider mode is allowed: {value}");
    let wide = value["session"]["id"].as_str().expect("id").to_string();
    assert_eq!(fixture.detail(&wide)["approve"], "always");

    let (status, value) = fixture.create_with(Some("general"), Some("sometimes"));
    assert_eq!(status, 400, "unknown mode: {value}");
    assert_eq!(value["error"]["message"], "unknown approval mode");
    assert_eq!(value["error"]["details"]["approve"], "sometimes");
    assert_eq!(
        value["error"]["details"]["known"],
        json!(["never", "web", "always"])
    );
}

#[test]
fn a_server_that_exposed_no_approval_choice_refuses_a_named_one() {
    let fixture = Fixture::start(
        "no-approvals",
        Options {
            addr: "127.0.0.1:0".to_string(),
            data_dir: unique_dir("no-approvals"),
            version: "workbench-route-test".to_string(),
            workspace_write: true,
            workbenches: catalog(),
            default_workbench: "general".to_string(),
            ..Options::default()
        },
    );
    let (status, value) = fixture.create_with(Some("general"), Some("never"));
    assert_eq!(status, 400, "named mode with no exposed choice: {value}");
    assert_eq!(value["error"]["details"]["known"], json!([]));

    let (status, value) = fixture.create_with(Some("general"), None);
    assert_eq!(status, 201, "omit is still valid: {value}");
    let session = value["session"]["id"].as_str().expect("id");
    assert!(fixture.detail(session).get("approve").is_none());
}

#[test]
fn a_switch_needs_a_key_a_slug_and_a_pack_this_server_offers() {
    let fixture = Fixture::serving("switch-validation");
    let (_, value) = fixture.create(Some("writing"));
    let session = value["session"]["id"].as_str().expect("id").to_string();

    let (status, value) = fixture.api(
        "POST",
        &format!("/api/sessions/{session}/workbench"),
        Some(&json!({ "workbench": "coding" })),
        &[],
    );
    assert_eq!(status, 428, "missing key: {value}");

    let (status, value) = fixture.switch(&session, "   ", "key-blank");
    assert_eq!(status, 422, "blank slug: {value}");

    let (status, value) = fixture.switch(&session, "nope", "key-unknown");
    assert_eq!(status, 400, "unknown slug: {value}");
    assert_eq!(
        value["error"]["details"]["known"],
        json!(["general", "chat", "coding", "writing"])
    );

    let (status, _) = fixture.switch("s_does_not_exist", "coding", "key-missing");
    assert_eq!(status, 404);

    // None of those refusals may leave a row behind.
    assert!(fixture
        .rows(&session)
        .iter()
        .all(|row| row["type"] != "workbench/switch"));
    assert_eq!(fixture.detail(&session)["workbench"], "writing");
}

#[test]
fn a_switch_appends_one_row_and_a_replay_appends_none() {
    let fixture = Fixture::serving("switch-replay");
    let (_, value) = fixture.create(Some("writing"));
    let session = value["session"]["id"].as_str().expect("id").to_string();

    let (status, value) = fixture.switch(&session, "coding", "key-one");
    assert_eq!(status, 201, "switch: {value}");
    assert_eq!(value["workbench"], "coding");
    assert_eq!(value["from"], "writing");
    assert_eq!(value["sessionId"], json!(session));
    let seq = value["seq"].as_u64().expect("seq");
    assert!(seq > 1, "the switch follows session/start");

    let (status, replay) = fixture.switch(&session, "coding", "key-one");
    assert_eq!(status, 200, "replay: {replay}");
    assert_eq!(replay["seq"], json!(seq));
    assert_eq!(replay["from"], "writing");

    let rows = fixture.rows(&session);
    let switches: Vec<&Value> = rows
        .iter()
        .filter(|row| row["type"] == "workbench/switch")
        .collect();
    assert_eq!(switches.len(), 1, "a replay must not append a second row");
    assert_eq!(switches[0]["payload"]["workbench"], "coding");
    assert_eq!(switches[0]["payload"]["from"], "writing");
    assert_eq!(switches[0]["payload"]["idempotencyKey"], "key-one");
    assert_eq!(switches[0]["seq"], json!(seq));
    assert_eq!(fixture.detail(&session)["workbench"], "coding");

    // A second, different switch wins: the reader folds the last row.
    let (status, value) = fixture.switch(&session, "writing", "key-two");
    assert_eq!(status, 201, "second switch: {value}");
    assert_eq!(value["from"], "coding");
    assert_eq!(fixture.detail(&session)["workbench"], "writing");

    // The regression this pins: replaying the *first* key now that the state has
    // moved on must still answer with the row that key wrote, not with a `from`
    // recomputed from today's state.
    let (status, late) = fixture.switch(&session, "coding", "key-one");
    assert_eq!(status, 200, "late replay: {late}");
    assert_eq!(late["seq"], json!(seq));
    assert_eq!(late["from"], "writing");
    assert_eq!(late["workbench"], "coding");
    assert_eq!(fixture.detail(&session)["workbench"], "writing");
}

#[test]
fn a_running_turn_keeps_the_pack_it_started_with() {
    let stop = Arc::new(AtomicBool::new(false));
    let runner_stop = Arc::clone(&stop);
    let slot: Arc<Mutex<Option<Server>>> = Arc::new(Mutex::new(None));
    let runner_slot = Arc::clone(&slot);
    let mut options = offered(unique_dir("switch-busy"));
    options.new_runner = Some(Arc::new(move |_| {
        Arc::new(HoldRunner {
            stop: Arc::clone(&runner_stop),
            server: Arc::clone(&runner_slot),
        })
    }));
    let fixture = Fixture::start("switch-busy", options);
    *slot.lock().expect("server slot") = Some(fixture.server.clone());
    let (_, value) = fixture.create(Some("coding"));
    let session = value["session"]["id"].as_str().expect("id").to_string();

    let (status, value) = fixture.api(
        "POST",
        &format!("/api/sessions/{session}/messages"),
        Some(&json!({ "text": "hold on" })),
        &[("Idempotency-Key", "message-key")],
    );
    assert_eq!(status, 202, "message: {value}");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if fixture.detail(&session)["status"] == "running" {
            break;
        }
        assert!(Instant::now() < deadline, "turn never became running");
        thread::sleep(Duration::from_millis(5));
    }

    let (status, value) = fixture.switch(&session, "writing", "key-busy");
    assert_eq!(status, 409, "switch during a turn: {value}");
    assert_eq!(value["error"]["details"]["turn"], 1);
    assert_eq!(value["error"]["details"]["workbench"], "writing");
    assert_eq!(fixture.detail(&session)["workbench"], "coding");

    // Once the turn is over the same switch is accepted, and the refused one
    // left no row and no idempotency entry behind.
    stop.store(true, Ordering::Relaxed);
    fixture.wait_idle(&session);
    let (status, value) = fixture.switch(&session, "writing", "key-busy");
    assert_eq!(status, 201, "switch after the turn: {value}");
    assert_eq!(value["from"], "coding");
    assert_eq!(fixture.detail(&session)["workbench"], "writing");
}
