//! The append-only event log.
//!
//! A session is a file. Every reader reconstructs state by replaying it, so
//! this module owns the two things replay cannot recover on its own: sequence
//! assignment (dense, one writer at a time) and crash repair (a torn final
//! line is truncated away before the file is opened for append again).

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use agent_evolution_core::event::FORMAT_VERSION;
use agent_evolution_core::{Error, ErrorKind, Event, Result};

/// How often the store calls `fsync`.
///
/// `sync_every <= 1` means every append, which is the default because losing
/// the last record of a session is what the log exists to prevent. A larger
/// value trades a window of loss for throughput in bulk imports.
#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    pub sync_every: usize,
    pub no_fsync: bool,
}

struct Inner {
    file: Option<File>,
    path: PathBuf,
    seq: u64,
    /// Byte offset just past the last complete record this handle has seen.
    /// `append` compares it with the file length under the sidecar lock, so a
    /// cached handle notices another process's write without a full scan.
    known_len: u64,
    /// True while [`Store::lock_exclusive`] holds the cross-process sidecar
    /// lock for this handle. `append` must not try to take it again: Windows
    /// file locks are per handle, and two locks in one process conflict.
    external_lock: bool,
    pending: usize,
    options: Options,
}

/// An exclusive cross-process write guard for a session log.
///
/// The lock lives on a sidecar file (`<log>.lock`), not on the log itself:
/// Windows file locks are mandatory, and locking the log would deny readers
/// while an append is in flight. The guard releases the lock when dropped.
pub struct StoreLock<'a> {
    store: &'a Store,
    file: File,
}

impl Drop for StoreLock<'_> {
    fn drop(&mut self) {
        let mut inner = self.store.lock();
        inner.external_lock = false;
        let _ = self.file.unlock();
    }
}

/// An open session log. All methods take `&self` and serialise on one mutex:
/// two writers appending at once is the case where "dense seq" is decided.
pub struct Store {
    inner: Mutex<Inner>,
}

impl Store {
    /// Open (or create) `path`, repairing a torn final line first.
    ///
    /// The version check happens before any truncation. A v2 log is someone
    /// else's truth; rewriting even its torn tail would destroy data this
    /// build cannot interpret, so refusal must be complete.
    ///
    /// Repair and the initial scan run under the same sidecar lock every
    /// append uses. Without it two processes opening one log could race, and
    /// the second could truncate the first's half-written record.
    pub fn open(path: impl AsRef<Path>, options: Options) -> Result<Store> {
        let path = path.as_ref().to_path_buf();
        let _lock = lock_sidecar(&path)?;
        let (seq, good) = scan_log(&path)?;
        let mut known_len = 0u64;
        if let Some(good) = good {
            let size = std::fs::metadata(&path)?.len();
            if size > good {
                // Windows returns "Access is denied" when `set_len` is called
                // on a handle opened with O_APPEND. Truncate through a plain
                // write handle, then drop it before opening the append handle.
                truncate_log(&path, good)?;
            }
            known_len = good;
        }
        let file = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .open(&path)?;
        Ok(Store {
            inner: Mutex::new(Inner {
                file: Some(file),
                path,
                seq,
                known_len,
                external_lock: false,
                pending: 0,
                options,
            }),
        })
    }

    /// Append one record and return the sequence number assigned to it.
    ///
    /// The caller's `v`, `seq`, `ts` (when zero) and `id` (when empty) are
    /// overwritten: the log is the only place identity and order exist, and a
    /// caller that supplies them could supply them wrongly.
    pub fn append(&self, event: &Event) -> Result<u64> {
        let mut inner = self.lock();
        let _lock = if inner.external_lock {
            None
        } else {
            // Take the sidecar lock before waiting on this handle's mutex.
            // `lock_exclusive` does the same, so neither order can deadlock
            // with a guard that holds the lock and then reads the log.
            let path = inner.path.clone();
            drop(inner);
            let lock = lock_sidecar(&path)?;
            inner = self.lock();
            Some(lock)
        };
        if _lock.is_some() {
            refresh_locked(&mut inner)?;
        }
        let Inner {
            file,
            seq,
            known_len,
            pending,
            options,
            ..
        } = &mut *inner;
        let file = file
            .as_mut()
            .ok_or_else(|| Error::new(ErrorKind::Conflict, "store: append after close"))?;

        let mut record = event.clone();
        record.v = FORMAT_VERSION;
        record.seq = *seq + 1;
        if record.ts == 0 {
            record.ts = now_millis()?;
        }
        if record.id.is_empty() {
            record.id = agent_evolution_core::new_id()?;
        }
        record.validate()?;

        let line = record.canonical()?;
        file.write_all(line.as_bytes())?;
        file.write_all(b"\n")?;
        // Advance the counter only after the bytes are in the file: a failed
        // write that still bumped `seq` would leave a hole in the log.
        *seq = record.seq;
        *known_len += line.len() as u64 + 1;
        *pending += 1;

        if !options.no_fsync && (options.sync_every <= 1 || *pending >= options.sync_every) {
            file.sync_data()?;
            *pending = 0;
        }
        Ok(record.seq)
    }

    /// Call `f` for every record whose `seq` is at least `after_seq`.
    ///
    /// Reading and appending share the mutex, so a reader never observes the
    /// half-written line an appender is in the middle of emitting.
    pub fn read_from<F>(&self, after_seq: u64, mut f: F) -> Result<()>
    where
        F: FnMut(&Event) -> Result<()>,
    {
        let mut inner = self.lock();
        let file = inner
            .file
            .as_mut()
            .ok_or_else(|| Error::new(ErrorKind::Conflict, "store: read after close"))?;
        file.seek(SeekFrom::Start(0))?;
        let mut data = Vec::new();
        file.read_to_end(&mut data)?;

        for chunk in data.split(|&b| b == b'\n') {
            if chunk.iter().all(|b| b.is_ascii_whitespace()) {
                continue;
            }
            let text = std::str::from_utf8(chunk).map_err(|e| {
                Error::new(ErrorKind::Json, format!("store: log is not UTF-8: {e}"))
            })?;
            let event = Event::parse_line(text.trim())?;
            if event.seq >= after_seq {
                f(&event)?;
            }
        }
        Ok(())
    }

    /// Call `f` for every record stored at or after byte `offset`, and return
    /// the offset just past the last complete line consumed.
    ///
    /// `read_from` re-reads and re-parses the whole file. A resident process
    /// that folds the log once per turn needs only the tail, and at 100k events
    /// the difference is 1.8 s of work before the first byte reaches the model.
    ///
    /// A trailing partial line is **not** consumed: either another process is
    /// midway through its own append, or the file was torn and the next `open`
    /// will repair it. Returning the position before it is what lets the next
    /// call pick the line up whole instead of failing on half a record.
    pub fn read_after<F>(&self, offset: u64, mut f: F) -> Result<u64>
    where
        F: FnMut(&Event) -> Result<()>,
    {
        let mut inner = self.lock();
        let file = inner
            .file
            .as_mut()
            .ok_or_else(|| Error::new(ErrorKind::Conflict, "store: read after close"))?;
        let end = file.metadata()?.len();
        if end <= offset {
            return Ok(offset);
        }
        // Reads seek; writes do not care where the cursor is, because the file
        // is opened `append(true)` and every write goes to the end regardless.
        file.seek(SeekFrom::Start(offset))?;
        let mut data = Vec::new();
        std::io::Read::by_ref(file)
            .take(end - offset)
            .read_to_end(&mut data)?;

        let mut position = offset;
        let mut start = 0usize;
        while let Some(rel) = data[start..].iter().position(|&b| b == b'\n') {
            let stop = start + rel;
            let text = &data[start..stop];
            start = stop + 1;
            position = offset + start as u64;
            if text.iter().all(|b| b.is_ascii_whitespace()) {
                continue;
            }
            let line = std::str::from_utf8(text).map_err(|e| {
                Error::new(ErrorKind::Json, format!("store: log is not UTF-8: {e}"))
            })?;
            let event = Event::parse_line(line.trim())?;
            f(&event)?;
        }
        Ok(position)
    }

    pub fn last_seq(&self) -> u64 {
        self.lock().seq
    }

    /// Take the cross-process write lock and refresh this handle's view of the
    /// log. The returned guard must be held across the whole read-decide-write
    /// sequence (goal CAS, for example); [`Store::append`] will not try to take
    /// the same lock again while the guard is alive.
    ///
    /// Blocking is deliberate: an append is short, and a stale CAS that cannot
    /// acquire the lock should wait rather than fail with a different error.
    pub fn lock_exclusive(&self) -> Result<StoreLock<'_>> {
        let path = self.lock().path.clone();
        // Sidecar first, handle mutex second — the same order `append` uses.
        // Taking the handle mutex first would deadlock against a guard holder
        // that is waiting to take it for `read_from`.
        let file = lock_sidecar(&path)?;
        let mut inner = self.lock();
        if inner.external_lock {
            let _ = file.unlock();
            return Err(Error::new(
                ErrorKind::Conflict,
                "store: this handle already holds the exclusive write lock",
            ));
        }
        inner.external_lock = true;
        if let Err(error) = refresh_locked(&mut inner) {
            inner.external_lock = false;
            let _ = file.unlock();
            return Err(error);
        }
        drop(inner);
        Ok(StoreLock { store: self, file })
    }

    pub fn path(&self) -> PathBuf {
        self.lock().path.clone()
    }

    /// Force the pending batch to disk. Safe to call when nothing is pending.
    pub fn sync(&self) -> Result<()> {
        let mut inner = self.lock();
        let Inner {
            file,
            pending,
            options,
            ..
        } = &mut *inner;
        let file = match file.as_mut() {
            // Closing is a flush point; a later sync has nothing to do and
            // should not turn ordinary teardown into an error.
            None => return Ok(()),
            Some(file) => file,
        };
        if *pending == 0 && !options.no_fsync {
            return Ok(());
        }
        file.sync_data()?;
        *pending = 0;
        Ok(())
    }

    /// Flush and close. Idempotent: a second close is a no-op, so teardown code
    /// may close defensively without carrying a flag.
    pub fn close(&self) -> Result<()> {
        let mut inner = self.lock();
        let Inner {
            file,
            pending,
            options,
            ..
        } = &mut *inner;
        let Some(handle) = file.take() else {
            return Ok(());
        };
        if !options.no_fsync {
            handle.sync_data()?;
        }
        *pending = 0;
        Ok(())
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A poisoned mutex means another thread panicked mid-operation. The
        // on-disk format is still the truth, so recover the guard rather than
        // turning every later call into a panic of its own.
        self.inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

/// Read every complete record as a JSON value, refusing the whole file when a
/// record carries a version this build does not understand.
///
/// This is the reader the server must use instead of `serde_json::from_str`
/// per line. Two rules are deliberately different from a plain JSON scan:
///
/// - A trailing line without `\n` is torn, not a record. It is ignored so a
///   reader never applies half an append.
/// - A syntactically valid object without a recognised `v` is an unknown
///   version, not "foreign data". The freeze in `docs/contracts/events-v1.md`
///   says an unknown version is an error and the whole file must be refused.
///
/// Malformed JSON (a torn or foreign line) is skipped: the type is data, but a
/// version is a contract. Payload members are not validated here; callers that
/// need an [`Event`] use `Event::from_value`.
pub fn read_values(path: impl AsRef<Path>) -> Result<Vec<serde_json::Value>> {
    let path = path.as_ref();
    let content = std::fs::read_to_string(path)?;
    let mut out = Vec::new();
    for line in content.split_inclusive('\n') {
        if !line.ends_with('\n') {
            break;
        }
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        let value: serde_json::Value = match serde_json::from_str(text) {
            Ok(value) => value,
            Err(_) => continue,
        };
        match value.get("v").and_then(serde_json::Value::as_u64) {
            Some(v) if v == FORMAT_VERSION as u64 => {}
            Some(v) => {
                return Err(Error::new(
                    ErrorKind::UnsupportedVersion,
                    format!(
                        "store: unsupported event version v{v} in {}; this build reads v{FORMAT_VERSION}",
                        path.display()
                    ),
                ))
            }
            None => {
                return Err(Error::new(
                    ErrorKind::UnsupportedVersion,
                    format!(
                        "store: record without a version in {}; this build reads v{FORMAT_VERSION}",
                        path.display()
                    ),
                ))
            }
        }
        out.push(value);
    }
    Ok(out)
}

/// A cursor over a growing log, for a resident reader such as the WebSocket
/// tail. Unlike [`read_values`], each call reads only bytes after the last
/// complete line, so a 25 ms poll does not re-parse the whole session.
pub struct Tail {
    file: File,
    path: PathBuf,
}

impl Tail {
    pub fn open(path: impl AsRef<Path>) -> Result<Tail> {
        let path = path.as_ref().to_path_buf();
        Ok(Tail {
            file: File::open(&path)?,
            path,
        })
    }

    /// Read records starting at `offset` and return the offset just past the
    /// last complete line. A trailing partial line is left for the next call.
    pub fn read_after(&mut self, offset: u64) -> Result<(Vec<serde_json::Value>, u64)> {
        let mut end = self.file.metadata()?.len();
        // A rotated or truncated log is not a tail any more. Start over rather
        // than seek past EOF and silently stop delivering events.
        let mut start_offset = offset;
        if end < start_offset {
            self.file = File::open(&self.path)?;
            start_offset = 0;
            end = self.file.metadata()?.len();
        }
        if end <= start_offset {
            return Ok((Vec::new(), start_offset));
        }
        self.file.seek(SeekFrom::Start(start_offset))?;
        let mut data = Vec::new();
        std::io::Read::by_ref(&mut self.file)
            .take(end - start_offset)
            .read_to_end(&mut data)?;

        let mut values = Vec::new();
        let mut position = start_offset;
        let mut start = 0usize;
        while let Some(relative) = data[start..].iter().position(|&byte| byte == b'\n') {
            let stop = start + relative;
            let text = &data[start..stop];
            start = stop + 1;
            position = start_offset + start as u64;
            if text.iter().all(|byte| byte.is_ascii_whitespace()) {
                continue;
            }
            let line = std::str::from_utf8(text).map_err(|error| {
                Error::new(ErrorKind::Json, format!("store: log is not UTF-8: {error}"))
            })?;
            // A syntactically broken line is skipped: it was never a complete
            // record, and the next full scan will truncate it as a torn tail.
            // A *version* mismatch is different and must refuse the whole file
            // (see the `v` match below): skipping a newer record would silently
            // change what this build believes the session did.
            let value: serde_json::Value = match serde_json::from_str(line.trim()) {
                Ok(value) => value,
                Err(_) => continue,
            };
            match value.get("v").and_then(serde_json::Value::as_u64) {
                Some(v) if v == FORMAT_VERSION as u64 => {}
                Some(v) => {
                    return Err(Error::new(
                        ErrorKind::UnsupportedVersion,
                        format!(
                        "store: unsupported event version v{v}; this build reads v{FORMAT_VERSION}"
                    ),
                    ))
                }
                None => {
                    return Err(Error::new(
                        ErrorKind::UnsupportedVersion,
                        format!(
                            "store: record without a version; this build reads v{FORMAT_VERSION}"
                        ),
                    ))
                }
            }
            values.push(value);
        }
        Ok((values, position))
    }
}

/// Result of the open-time scan: `(last_seq, byte offset after the last
/// complete record)`. A missing file is `(0, None)` and is created by the
/// caller; a file that exists but has no complete record is `(0, Some(0))`.
fn scan_log(path: &Path) -> Result<(u64, Option<u64>)> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((0, None)),
        Err(e) => return Err(e.into()),
    };
    let mut data = Vec::new();
    file.read_to_end(&mut data)?;

    let mut last_seq = 0u64;
    let mut good = 0u64;
    let mut pos = 0usize;
    while pos < data.len() {
        // A record without a terminating newline is a torn write: the writer
        // died before it could commit the line, so it must not be parsed.
        let Some(relative) = data[pos..].iter().position(|&b| b == b'\n') else {
            break;
        };
        let end = pos + relative + 1;
        let line = &data[pos..end - 1];
        pos = end;

        let Ok(text) = std::str::from_utf8(line) else {
            break;
        };
        let text = text.trim();
        if text.is_empty() {
            // Blank lines are harmless; count them as part of the valid
            // prefix so a file ending in "\n\n" does not look torn.
            good = pos as u64;
            continue;
        }

        let tree: serde_json::Value = match serde_json::from_str(text) {
            Ok(tree) => tree,
            Err(_) => break,
        };
        match tree.get("v").and_then(serde_json::Value::as_u64) {
            Some(v) if v == FORMAT_VERSION as u64 => {}
            Some(v) => {
                return Err(Error::new(
                    ErrorKind::UnsupportedVersion,
                    format!(
                        "store: unsupported event version v{v} in {}; this build reads v{FORMAT_VERSION}",
                        path.display()
                    ),
                ))
            }
            None => {
                return Err(Error::new(
                    ErrorKind::UnsupportedVersion,
                    format!(
                        "store: record without a version in {}; this build reads v{FORMAT_VERSION}",
                        path.display()
                    ),
                ))
            }
        }

        // Cheap envelope check: enough to know whether this line is a
        // committed event before trusting its seq. Payload members are
        // deliberately not inspected here.
        let seq = tree
            .get("seq")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let id = tree
            .get("id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let session = tree
            .get("session")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let typ = tree
            .get("type")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let ts = tree
            .get("ts")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0);
        if seq == 0 || id.is_empty() || session.is_empty() || typ.is_empty() || ts <= 0 {
            break;
        }

        last_seq = seq;
        good = pos as u64;
    }
    Ok((last_seq, Some(good)))
}

pub(crate) fn now_millis() -> Result<i64> {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e| {
        Error::new(
            ErrorKind::Io,
            format!("store: system clock is before the Unix epoch: {e}"),
        )
    })?;
    i64::try_from(elapsed.as_millis())
        .map_err(|_| Error::new(ErrorKind::Io, "store: system clock is out of range"))
}

/// The sidecar file every writer locks. It is deliberately not the log: on
/// Windows a file lock is mandatory, and locking the log would make concurrent
/// readers fail while an append is in flight.
fn sidecar_path(path: &Path) -> PathBuf {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    // `sessions/` is a contract: the server and its tests expect every entry
    // there to be a `.jsonl` log. Keep locks in `data/locks/` beside it.
    let lock_dir = if parent.file_name().is_some_and(|name| name == "sessions") {
        parent.parent().unwrap_or(parent).join("locks")
    } else {
        parent.join("locks")
    };
    let mut name = path
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    name.push(".lock");
    lock_dir.join(name)
}

fn lock_sidecar(path: &Path) -> Result<File> {
    let lock_path = sidecar_path(path);
    if let Some(parent) = lock_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)?;
    file.lock().map_err(|error| {
        Error::new(
            ErrorKind::Conflict,
            format!(
                "store: could not lock {}: {error}; another process may be writing this session",
                lock_path.display()
            ),
        )
    })?;
    Ok(file)
}

fn truncate_log(path: &Path, good: u64) -> Result<()> {
    let truncate = OpenOptions::new().write(true).open(path)?;
    truncate.set_len(good)?;
    Ok(())
}

/// Bring a cached handle up to date before it assigns the next seq.
///
/// The common case is `size == known_len` and this is a metadata call plus a
/// comparison. A grown or truncated file falls back to the full scan used at
/// open; that path only runs when another process wrote since our last append.
fn refresh_locked(inner: &mut Inner) -> Result<()> {
    let path = inner.path.clone();
    let size = std::fs::metadata(&path)?.len();
    if size == inner.known_len {
        return Ok(());
    }
    let (seq, good) = scan_log(&path)?;
    let good = good.unwrap_or(0);
    if size > good {
        truncate_log(&path, good)?;
    }
    inner.seq = seq;
    inner.known_len = good;
    Ok(())
}
