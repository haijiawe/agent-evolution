//! Live remote-filesystem checks. Ignored by default because they need an SSH
//! server; run with:
//!
//! ```powershell
//! $env:HEARTH_SSH_TEST_TARGET='hearth@127.0.0.1'
//! $env:HEARTH_SSH_TEST_WORKSPACE='/workspace'
//! $env:HEARTH_SSH_TEST_PORT='2222'
//! $env:HEARTH_SSH_TEST_IDENTITY='C:\hearth-target\hearth-ssh-fs\id_ed25519'
//! cargo test -p hearth-tool --test remote_fs_live -- --ignored
//! ```
//!
//! The test proves the operations run in the remote directory and refuse a
//! symlink that leaves it. It is not part of `check.ps1`: a machine without the
//! container should not report a pass it did not earn.

use std::time::Duration;

use hearth_exec::Pipe;
use hearth_tool::builtin::{
    RemoteFs, RemoteFsEdit, RemoteFsGlob, RemoteFsGrep, RemoteFsRead, RemoteFsWrite,
};
use hearth_tool::{Call, RemoteShell, Tool};
use serde_json::json;

fn remote() -> (RemoteShell, String) {
    let target = std::env::var("HEARTH_SSH_TEST_TARGET").expect("HEARTH_SSH_TEST_TARGET");
    let workspace = std::env::var("HEARTH_SSH_TEST_WORKSPACE").expect("HEARTH_SSH_TEST_WORKSPACE");
    let identity = std::env::var("HEARTH_SSH_TEST_IDENTITY").expect("HEARTH_SSH_TEST_IDENTITY");
    let port: u16 = std::env::var("HEARTH_SSH_TEST_PORT")
        .expect("HEARTH_SSH_TEST_PORT")
        .parse()
        .expect("a numeric port");
    let shell = RemoteShell::new(target, workspace.clone())
        .expect("remote shell")
        .with_port(port)
        .with_identity(identity)
        .expect("identity");
    (shell, workspace)
}

fn call(name: &str, args: serde_json::Value) -> Call {
    Call::new("live-1", name, args, ".")
}

fn reset(shell: &RemoteShell) {
    let command = shell.command(
        "rm -rf ./* ./.[!.]* 2>/dev/null || true",
        Duration::from_secs(10),
    );
    let result = Pipe.run(command).expect("ssh");
    assert_eq!(result.exit_code, 0, "{:?}", result.stderr);
}

#[test]
#[ignore = "requires HEARTH_SSH_TEST_TARGET, WORKSPACE, PORT and IDENTITY"]
fn remote_file_tools_round_trip_and_refuse_an_escaping_symlink() {
    let (shell, workspace) = remote();
    reset(&shell);
    let fs = RemoteFs::new(shell.clone());

    let write = RemoteFsWrite::new(fs.clone()).call(call(
        "fs_write",
        json!({"path": "notes/hello.txt", "content": "alpha\nbeta\n"}),
    ));
    assert!(!write.is_error, "{}", write.output);
    assert!(write.output.contains("notes/hello.txt"), "{}", write.output);

    let read = RemoteFsRead::new(fs.clone()).call(call(
        "fs_read",
        json!({"path": "notes/hello.txt", "offset": 2, "limit": 1}),
    ));
    assert!(!read.is_error, "{}", read.output);
    assert_eq!(read.output, "beta\n");
    assert_eq!(read.meta.get("totalLines").unwrap(), &json!(2));

    let edit = RemoteFsEdit::new(fs.clone()).call(call(
        "fs_edit",
        json!({"path": "notes/hello.txt", "old": "alpha", "new": "gamma"}),
    ));
    assert!(!edit.is_error, "{}", edit.output);
    assert!(edit.output.contains("replaced 1"), "{}", edit.output);

    let glob = RemoteFsGlob::new(fs.clone()).call(call("fs_glob", json!({"pattern": "**/*.txt"})));
    assert!(!glob.is_error, "{}", glob.output);
    assert!(glob.output.contains("notes/hello.txt"), "{}", glob.output);

    let grep = RemoteFsGrep::new(fs.clone()).call(call(
        "fs_grep",
        json!({"pattern": "gamma", "include": "*.txt"}),
    ));
    assert!(!grep.is_error, "{}", grep.output);
    assert!(
        grep.output.contains("notes/hello.txt:1:"),
        "{}",
        grep.output
    );

    let file_grep = RemoteFsGrep::new(fs.clone()).call(call(
        "fs_grep",
        json!({"pattern": "gamma", "path": "notes/hello.txt"}),
    ));
    assert!(!file_grep.is_error, "{}", file_grep.output);
    assert!(
        file_grep.output.contains("notes/hello.txt:1:"),
        "{}",
        file_grep.output
    );

    let create_link = shell.command("ln -s /etc/passwd escape.txt", Duration::from_secs(10));
    let created = Pipe.run(create_link).expect("ssh");
    assert_eq!(created.exit_code, 0, "{:?}", created.stderr);

    let escaped =
        RemoteFsRead::new(fs.clone()).call(call("fs_read", json!({"path": "escape.txt"})));
    assert!(escaped.is_error, "{}", escaped.output);
    assert!(
        escaped.output.contains("outside the remote workspace"),
        "{}",
        escaped.output
    );

    let escaped_write = RemoteFsWrite::new(fs.clone()).call(call(
        "fs_write",
        json!({"path": "escape.txt", "content": "must-not-land-in-etc\n"}),
    ));
    assert!(escaped_write.is_error, "{}", escaped_write.output);
    assert!(
        escaped_write
            .output
            .contains("outside the remote workspace"),
        "{}",
        escaped_write.output
    );

    let outside_parent = RemoteFsWrite::new(fs.clone()).call(call(
        "fs_write",
        json!({"path": "../outside.txt", "content": "nope"}),
    ));
    assert!(outside_parent.is_error, "{}", outside_parent.output);

    let cleanup = shell.command(
        "rm -rf ./* ./.[!.]* 2>/dev/null || true",
        Duration::from_secs(10),
    );
    let _ = Pipe.run(cleanup);

    assert_eq!(workspace, shell.workspace());
}
