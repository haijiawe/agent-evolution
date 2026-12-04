//! 记忆库：跨会话、只追加的一行行「值得记住的事」。
//!
//! 为什么它不住在会话日志里：AGENTS.md 法则 1 说事件日志是唯一的真相，而记忆是
//! **跨会话**的。写进某一份 `<id>.jsonl` 会让「换个会话就忘光」，删掉那条会话时
//! 还会顺手删掉别人的经验。所以它有自己的文件、自己的 seq 计数器，规则照抄
//! `docs/contracts/events-v1.md` 的 §3（不变式）与 §5（只追加）。
//!
//! 三条由此推出的规矩，缺一条这份存储就不可信：
//!
//! 1. **只追加，忘记也是一行。** `forget` 追加的是 `{"forget":"<id>"}`，不是把旧行
//!    抹掉。重写整个文件意味着一次崩溃能吃掉全部记忆，而用户有权重启；也只有
//!    只追加，「第 N 行是什么」才永远说得清。
//! 2. **seq 从 1 开始、稠密、递增。** 折叠时按位置校验，跳号即损坏。补一个 seq 会
//!    让两行争夺同一个位置，而读者没有第三个来源来仲裁。
//! 3. **读不懂就是错误，绝不是空列表。** 空列表必须只意味着「什么都没存过」。一个
//!    吞掉解析错误的读取器会让损坏的记忆看起来像刚装好的记忆，操作者永远查不出来
//!    —— 这正是法则 3 说的 fail closed。
//!
//! 写入顺序是「先算 seq、再写一行、再 sync_all」，与 `crates/session/src/store.rs:115`
//! 的会话日志一致：报告成功之前，字节已经在盘上。

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use hearth_core::new_id;
use hearth_protocol::{memory_scope, MemoryEntry, MemoryForgetRow, MemoryList};
use serde::{Deserialize, Serialize};

/// 这份文件的版本。法则 2：未知的**版本**是错误，未知的**成员**是数据。
const VERSION: u8 = 1;
/// 目 录名来自 `server::MEMORY_DIR`，不在这里再写一遍：两份常量各自漂移，路由就会
/// 读一个没人写的目录，而空列表看着完全合理。
use crate::server::{workspace_key, MEMORY_DIR};

const FILE: &str = "memory.jsonl";

/// 读取或追加为什么失败。每一个都对应一句能让人行动的话，没有一个能退化成空列表。
#[derive(Debug)]
pub enum Problem {
    /// 磁盘、权限、句柄。文件在不在都可能是它。
    Io(String),
    /// 文件在，但字节不是这份契约的形状（含不认识的 `v`、跳号的 `seq`、中间的坏行）。
    Corrupt(String),
    /// 要忘记的 id 不在活着的集合里：调用方在忘一件不存在的事。
    Unknown(String),
    /// 请求本身不成立（空白正文、缺 workspace）。对应 HTTP 422，且**不追加任何字节**。
    Invalid(String),
    /// 我们自己编不出这一行（没有熵、JSON 编不出来）。写不进去就是 500。
    Encode(String),
}

/// 一行落在盘上的记录。entry 行有 `text`，forget 行有 `forget`，两者不同时出现。
///
/// 字段顺序就是 JSON 的键顺序，所以一个 entry 行是
/// `{"v":1,"seq":1,"id":"...","ts":...:,"scope":"global","workspace":"","text":"..."}`，
/// 一个 forget 行把末尾换成 `"forget":"<entry id>"`。
#[derive(Debug, Serialize, Deserialize)]
struct Row {
    v: u8,
    seq: u64,
    id: String,
    ts: i64,
    scope: String,
    #[serde(default)]
    workspace: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    forget: Option<String>,
}

// 记忆的比较键与会话层共用一条（`crate::server::workspace_key`）：两处各写一份，
// 迟早会出现「记忆认得出、会话认不出」的分裂。

/// `<dataDir>/memory/memory.jsonl`。这条路径是这份存储唯一的约定。
pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join(MEMORY_DIR).join(FILE)
}

/// `remember`/`forget` 的跨进程写锁。读—分配 seq—追加必须是一个临界区，否则两个
/// 进程会各自看到同一个 `last_seq`，写出两条 seq 相同的行，而 `read_rows` 会把
/// 整份文件判成损坏。锁文件与 session 日志的 sidecar 一样放在 `locks/` 下，不污染
/// 记忆目录本身。
struct WriteLock(File);

impl Drop for WriteLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn lock_for_write(data_dir: &Path) -> Result<WriteLock, Problem> {
    let dir = data_dir.join("locks");
    fs::create_dir_all(&dir).map_err(|error| Problem::Io(format!("{}: {error}", dir.display())))?;
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(dir.join(format!("{FILE}.lock")))
        .map_err(|error| Problem::Io(format!("{FILE}.lock: {error}")))?;
    file.lock()
        .map_err(|error| Problem::Io(format!("{FILE}.lock: {error}")))?;
    Ok(WriteLock(file))
}

/// 折出活着且匹配 `scope`/`workspace` 的条目。
///
/// 文件不存在是**事实**（还什么都没存过），返回空列表；其余任何失败都是 `Problem`。
/// 读取器不会把「读坏了」说成「是空的」。
pub fn report(data_dir: &Path, scope: &str, workspace: &str) -> Result<MemoryList, Problem> {
    let scope = check_scope(scope)?;
    let wanted = workspace_key(workspace);
    let file = path(data_dir);
    let (rows, _) = read_rows(&file)?;
    let live = fold(rows);
    let entries = live
        .into_iter()
        .filter(|row| {
            // 比较归一化后的键，不是原样的字符串：同一个目录的两种写法必须命中同一条。
            row.scope == scope
                && (scope == memory_scope::GLOBAL || workspace_key(&row.workspace) == wanted)
        })
        .map(|row| MemoryEntry {
            v: VERSION,
            seq: row.seq,
            id: row.id,
            ts: row.ts,
            scope: row.scope,
            workspace: row.workspace,
            text: row.text.unwrap_or_default(),
        })
        .collect();
    Ok(MemoryList {
        entries,
        path: file.display().to_string(),
    })
}

/// 追加一条 entry；同一 scope/workspace 里已有相同正文的活条目时返回它，不追加第二行。
///
/// 校验在写之前：空白正文、project 却没说 workspace，都是 422 且**一行都不写**。
/// 一个「先写再校验」的实现，会让被拒绝的请求在日志里留下证据，之后没法解释。
pub fn remember(
    data_dir: &Path,
    scope: &str,
    workspace: &str,
    text: &str,
    now_ms: i64,
) -> Result<MemoryEntry, Problem> {
    let scope = check_scope(scope)?;
    if text.trim().is_empty() {
        return Err(Problem::Invalid("text is required".to_string()));
    }
    // global 作用域没有工作区：强行留一个 workspace 会让折叠出两个「同一个 global」。
    let workspace = if scope == memory_scope::GLOBAL {
        String::new()
    } else {
        let trimmed = workspace.trim();
        if trimmed.is_empty() {
            return Err(Problem::Invalid(
                "a project-scoped memory needs a workspace".to_string(),
            ));
        }
        // 存归一化后的写法：读路径按同一个键比较，写进来的两种写法才不会各自成堆。
        // 显示用的原样路径仍然在返回体里（那是调用方给的），只有比较键被归一。
        workspace_key(trimmed)
    };
    let file = path(data_dir);
    let _lock = lock_for_write(data_dir)?;
    let (rows, last_seq) = read_rows(&file)?;
    // A repeated `remember` for the same live scope/workspace/text is a no-op:
    // it returns the existing entry instead of appending a second identical
    // line. This keeps the notebook and the prompt budget from filling with
    // copies of one fact, while a fact that was forgotten can be added again.
    if let Some(existing) = fold(rows).into_iter().find(|row| {
        row.scope == scope
            && row.workspace == workspace
            && row.text.as_deref().map(str::trim) == Some(text.trim())
    }) {
        return Ok(MemoryEntry {
            v: VERSION,
            seq: existing.seq,
            id: existing.id,
            ts: existing.ts,
            scope: existing.scope,
            workspace: existing.workspace,
            text: existing.text.unwrap_or_default(),
        });
    }
    let row = Row {
        v: VERSION,
        seq: last_seq + 1,
        id: new_id().map_err(|error| Problem::Encode(error.to_string()))?,
        ts: now_ms,
        scope: scope.to_string(),
        workspace: workspace.clone(),
        text: Some(text.to_string()),
        forget: None,
    };
    append_row(&file, &row)?;
    Ok(MemoryEntry {
        v: VERSION,
        seq: row.seq,
        id: row.id,
        ts: row.ts,
        scope: row.scope,
        workspace: row.workspace,
        text: text.to_string(),
    })
}

/// 追加一条 forget 行。未知 id 是 `Problem::Unknown`（404），且**一行都不写**。
pub fn forget(data_dir: &Path, id: &str, now_ms: i64) -> Result<MemoryForgetRow, Problem> {
    let id = id.trim();
    if id.is_empty() {
        return Err(Problem::Invalid("id is required".to_string()));
    }
    let file = path(data_dir);
    let _lock = lock_for_write(data_dir)?;
    let (rows, last_seq) = read_rows(&file)?;
    let target = match fold(rows).into_iter().find(|row| row.id == id) {
        Some(row) => row,
        None => return Err(Problem::Unknown(id.to_string())),
    };
    let row = Row {
        v: VERSION,
        seq: last_seq + 1,
        id: new_id().map_err(|error| Problem::Encode(error.to_string()))?,
        ts: now_ms,
        scope: target.scope.clone(),
        workspace: target.workspace.clone(),
        text: None,
        forget: Some(id.to_string()),
    };
    append_row(&file, &row)?;
    Ok(MemoryForgetRow {
        v: VERSION,
        seq: row.seq,
        id: row.id,
        ts: row.ts,
        scope: row.scope,
        workspace: row.workspace,
        forget: id.to_string(),
    })
}

fn check_scope(scope: &str) -> Result<&'static str, Problem> {
    match scope.trim() {
        memory_scope::GLOBAL => Ok(memory_scope::GLOBAL),
        memory_scope::PROJECT => Ok(memory_scope::PROJECT),
        other => Err(Problem::Invalid(format!(
            "scope must be '{}' or '{}', not '{other}'",
            memory_scope::GLOBAL,
            memory_scope::PROJECT
        ))),
    }
}

/// 读全部完整的行，返回（行, 最后一个 seq）。
///
/// 三种边界情形分开处理，因为它们意味着三件不同的事：
/// - **文件不存在**：还什么都没存过。空列表是事实。
/// - **末尾半行**（没有换行符、也解析不出来）：上次写到一半就崩了。那条记录从来没
///   被承诺过，所以读的时候跳过它 —— 但追加时必须拒绝，理由见 `append_row`。
/// - **中间任何一行坏掉**：文件被改过或者被合并过。这是损坏，报错，不猜。
fn read_rows(file: &Path) -> Result<(Vec<Row>, u64), Problem> {
    let bytes = match fs::read(file) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((Vec::new(), 0)),
        Err(error) => return Err(Problem::Io(format!("{}: {error}", file.display()))),
    };
    let text = String::from_utf8(bytes)
        .map_err(|_| Problem::Corrupt(format!("{}: not utf-8", file.display())))?;
    let ends_with_newline = text.ends_with('\n');
    let mut lines: Vec<&str> = text.split('\n').collect();
    if ends_with_newline {
        // split 在末尾换行之后必然留下一个空串，把它丢掉；别的时候空行是真的一行。
        lines.pop();
    }
    let mut rows = Vec::with_capacity(lines.len());
    let mut expected = 1u64;
    let mut last_seq = 0u64;
    for (index, line) in lines.iter().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let row: Row = match serde_json::from_str(line) {
            Ok(row) => row,
            Err(error) => {
                let is_tail = index + 1 == lines.len() && !ends_with_newline;
                if is_tail {
                    // 见上面的第二条：这条记录从未被承诺，跳过它，但记住它是半行。
                    break;
                }
                return Err(Problem::Corrupt(format!(
                    "{} line {}: invalid JSON: {error}",
                    file.display(),
                    index + 1
                )));
            }
        };
        if row.v != VERSION {
            return Err(Problem::Corrupt(format!(
                "{} line {}: unsupported memory version {} (want {VERSION})",
                file.display(),
                index + 1,
                row.v
            )));
        }
        if row.seq != expected {
            return Err(Problem::Corrupt(format!(
                "{} line {}: seq {} is not dense (want {expected})",
                file.display(),
                index + 1,
                row.seq
            )));
        }
        if row.id.trim().is_empty() {
            return Err(Problem::Corrupt(format!(
                "{} line {}: empty id",
                file.display(),
                index + 1
            )));
        }
        expected += 1;
        last_seq = row.seq;
        rows.push(row);
    }
    Ok((rows, last_seq))
}

/// 折叠：按顺序应用每一行。entry 覆盖同 id 的旧值（last write wins，§3），
/// forget 把目标 id 拿走。顺序由 seq 决定，跟 ts 无关 —— 时钟会倒退。
fn fold(rows: Vec<Row>) -> Vec<Row> {
    let mut live: Vec<Row> = Vec::new();
    for row in rows {
        match row.forget.as_deref() {
            Some(target) => live.retain(|old| old.id != target),
            None => {
                if let Some(slot) = live.iter_mut().find(|old| old.id == row.id) {
                    *slot = row;
                } else {
                    live.push(row);
                }
            }
        }
    }
    // 最老的在前面：记忆中心按时间读，而 seq 才是顺序的来源。
    live.sort_by_key(|row| row.seq);
    live
}

/// 写一行并 fsync。只有在字节已经落到盘上之后，调用方才敢回答 201。
///
/// 如果文件末尾没有换行（上一次写到一半、或者有人手工编辑过），先补一个换行再写：
/// 补一个换行是追加，不会改写任何既有字节；而直接接上去会把两行粘成一行，
/// 那才是真正的损坏。
fn append_row(file: &Path, row: &Row) -> Result<(), Problem> {
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| Problem::Io(format!("{}: {error}", parent.display())))?;
    }
    let mut line =
        serde_json::to_string(row).map_err(|error| Problem::Encode(error.to_string()))?;
    line.push('\n');
    let needs_break = match fs::read(file) {
        Ok(bytes) => bytes.last().is_some_and(|byte| *byte != b'\n'),
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(Problem::Io(format!("{}: {error}", file.display()))),
    };
    let mut handle = OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .map_err(|error| Problem::Io(format!("{}: {error}", file.display())))?;
    if needs_break {
        handle
            .write_all(b"\n")
            .map_err(|error| Problem::Io(format!("{}: {error}", file.display())))?;
    }
    handle
        .write_all(line.as_bytes())
        .map_err(|error| Problem::Io(format!("{}: {error}", file.display())))?;
    // 先 flush 再 sync_all：Write::write_all 只是进了用户态缓冲，fsync 之前都不算数。
    handle
        .flush()
        .map_err(|error| Problem::Io(format!("{}: {error}", file.display())))?;
    handle
        .sync_all()
        .map_err(|error| Problem::Io(format!("{}: {error}", file.display())))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    /// 两个线程同时 remember：没有 `lock_for_write` 时它们都会读到 `last_seq = 0`，
    /// 各写一条 seq 1，第二次读取就会把文件判成 seq 不稠密。锁内分配 seq 后，
    /// 两条记录必须是 1 和 2，且都可读回。
    #[test]
    fn concurrent_remember_allocates_dense_sequences() {
        let dir = std::env::temp_dir().join(format!(
            "hearth-memory-lock-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        fs::create_dir_all(&dir).expect("temp dir");
        let barrier = Arc::new(Barrier::new(2));
        let mut handles = Vec::new();
        for text in ["first", "second"] {
            let dir = dir.clone();
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                remember(&dir, memory_scope::GLOBAL, "", text, 1).expect("remember")
            }));
        }
        let entries: Vec<MemoryEntry> = handles
            .into_iter()
            .map(|handle| handle.join().expect("join"))
            .collect();
        let mut seqs: Vec<u64> = entries.iter().map(|entry| entry.seq).collect();
        seqs.sort_unstable();
        assert_eq!(
            seqs,
            vec![1, 2],
            "both writers must get distinct dense seqs"
        );

        let listed = report(&dir, memory_scope::GLOBAL, "").expect("report");
        assert_eq!(listed.entries.len(), 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn remembering_the_same_text_twice_returns_the_first_entry() {
        let dir = std::env::temp_dir().join(format!(
            "hearth-memory-duplicate-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        fs::create_dir_all(&dir).expect("temp dir");
        let first = remember(&dir, memory_scope::GLOBAL, "", "the build uses MSVC", 1)
            .expect("first remember");
        let second = remember(&dir, memory_scope::GLOBAL, "", "  the build uses MSVC  ", 2)
            .expect("second remember");
        assert_eq!(second.id, first.id);
        assert_eq!(second.seq, first.seq);
        assert_eq!(second.ts, first.ts);
        let listed = report(&dir, memory_scope::GLOBAL, "").expect("report");
        assert_eq!(listed.entries.len(), 1);
        let (rows, _) = read_rows(&path(&dir)).expect("rows");
        assert_eq!(rows.len(), 1, "the duplicate must not append a second row");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_same_text_in_a_different_scope_is_a_different_entry() {
        let dir = std::env::temp_dir().join(format!(
            "hearth-memory-scope-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        fs::create_dir_all(&dir).expect("temp dir");
        let global = remember(&dir, memory_scope::GLOBAL, "", "prefers tabs", 1).expect("global");
        let project = remember(
            &dir,
            memory_scope::PROJECT,
            "/tmp/project",
            "prefers tabs",
            2,
        )
        .expect("project");
        assert_ne!(global.id, project.id);
        assert_eq!(
            report(&dir, memory_scope::GLOBAL, "")
                .expect("global list")
                .entries
                .len(),
            1
        );
        assert_eq!(
            report(&dir, memory_scope::PROJECT, "/tmp/project")
                .expect("project list")
                .entries
                .len(),
            1
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_forgotten_fact_can_be_remembered_again() {
        let dir = std::env::temp_dir().join(format!(
            "hearth-memory-readd-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        fs::create_dir_all(&dir).expect("temp dir");
        let first = remember(
            &dir,
            memory_scope::GLOBAL,
            "",
            "deploy on Fridays is forbidden",
            1,
        )
        .expect("remember");
        forget(&dir, &first.id, 2).expect("forget");
        let second = remember(
            &dir,
            memory_scope::GLOBAL,
            "",
            "deploy on Fridays is forbidden",
            3,
        )
        .expect("remember again");
        assert_ne!(second.id, first.id);
        let listed = report(&dir, memory_scope::GLOBAL, "").expect("report");
        assert_eq!(listed.entries.len(), 1);
        assert_eq!(listed.entries[0].id, second.id);
        let _ = fs::remove_dir_all(&dir);
    }
}
