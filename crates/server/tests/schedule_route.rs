//! `GET /api/schedules` on a real loopback listener: shapes, empty state,
//! and the diagnostic an unreadable registry produces.
//!
//! The route is a read of `<dataDir>/schedules/tasks.json`; these cases build
//! that file with `hearth_schedule::Registry` so they exercise the answer,
//! not `hearth schedule add`.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use hearth_schedule::{Registry, Task};
use hearth_server::api::Options;
use hearth_server::Server;

static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

struct TempGuard(PathBuf);

impl Drop for TempGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// One server on an ephemeral port, one temp data dir, one GET helper.
struct Fixture {
    addr: String,
    token: String,
    data_dir: PathBuf,
    _temp: TempGuard,
}

impl Fixture {
    fn start(label: &str) -> Self {
        let data_dir = std::env::temp_dir().join(format!(
            "hearth-schedule-route-{}-{}-{}",
            label,
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&data_dir);
        fs::create_dir_all(&data_dir).expect("data dir");
        let options = Options {
            addr: "127.0.0.1:0".to_string(),
            data_dir: data_dir.clone(),
            version: "schedule-route-test".to_string(),
            poll_interval: Duration::from_millis(2),
            delta_interval: Duration::from_millis(2),
            ..Options::default()
        };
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
            data_dir: data_dir.clone(),
            _temp: TempGuard(data_dir),
        }
    }

    fn get(&self, path: &str) -> String {
        let bearer = format!("Bearer {}", self.token);
        let origin = format!("http://{}", self.addr);
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nX-Hearth-Protocol: 1\r\nOrigin: {origin}\r\nAuthorization: {bearer}\r\n\r\n",
            self.addr
        );
        let mut stream = TcpStream::connect(&self.addr).expect("connect");
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        stream.write_all(request.as_bytes()).expect("write");
        let mut response = Vec::new();
        stream.read_to_end(&mut response).expect("read");
        let split = response
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .expect("header terminator");
        String::from_utf8(response[split + 4..].to_vec()).expect("utf8 body")
    }
}

#[test]
fn a_missing_registry_is_an_empty_list_and_still_names_the_path() {
    let fixture = Fixture::start("empty");
    let body = fixture.get("/api/schedules");
    assert!(body.contains("\"tasks\":[]"), "{body}");
    // The path is reported even when the file does not exist: an operator has
    // to be able to find where the registry would live.
    assert!(body.contains("tasks.json"), "{body}");
}

#[test]
fn a_recorded_task_reports_its_rule_and_a_next_occurrence() {
    let fixture = Fixture::start("one");
    // 与 CLI 一致：单数 `schedule`（crates/cli/src/schedulecmd.rs:208）。
    let registry = Registry::open(fixture.data_dir.join("schedule"));
    let task = Task::new(
        "FREQ=DAILY;BYHOUR=9;BYMINUTE=0",
        "stand up",
        1_794_873_600_000,
        1_794_873_600_000,
    );
    registry.add(task).expect("add");

    let body = fixture.get("/api/schedules");
    assert!(body.contains("stand up"), "{body}");
    assert!(body.contains("FREQ=DAILY"), "{body}");
    assert!(body.contains("\"nextMs\":"), "{body}");
    assert!(!body.contains("\"nextMs\":null"), "{body}");
}

#[test]
fn an_unreadable_registry_explains_itself_instead_of_failing() {
    let fixture = Fixture::start("broken");
    fs::create_dir_all(fixture.data_dir.join("schedule")).expect("schedule dir");
    // An empty file is not an empty list: the registry refuses it precisely so
    // the next save cannot erase every schedule. The route must say so.
    fs::write(fixture.data_dir.join("schedule").join("tasks.json"), "").expect("write");

    let body = fixture.get("/api/schedules");
    assert!(body.contains("\"tasks\":[]"), "{body}");
    assert!(body.contains("could not be read"), "{body}");
}
