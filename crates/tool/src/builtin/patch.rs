//! `fs_apply_patch`: apply a Codex-style, multi-file patch.
//!
//! The patch is parsed and every hunk is applied in memory before a single
//! byte is written. A missing file, an outside path, a duplicate path, a bad
//! hunk, or a non-UTF-8 file refuses the whole patch. The write phase itself is
//! not a transaction across files: an I/O failure after some files were written
//! is reported as partial, with the paths that already changed.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::json;

use crate::builtin::checkpoint;
use crate::builtin::fs as fs_tool;
use crate::builtin::lines;
use crate::contract::{
    decode_args, Call, Result as ToolResult, CODE_IO_ERROR, CODE_NOT_FOUND, ERR_BAD_ARGS,
};
use crate::Tool;

const BEGIN_PATCH: &str = "*** Begin Patch";
const END_PATCH: &str = "*** End Patch";
const ADD_FILE: &str = "*** Add File: ";
const UPDATE_FILE: &str = "*** Update File: ";
const DELETE_FILE: &str = "*** Delete File: ";
const MAX_PATCH_BYTES: usize = 16 << 20;
const MAX_FILE_BYTES: u64 = 8 << 20;

pub struct FsApplyPatch;

#[derive(Deserialize)]
struct ApplyArgs {
    patch: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlanOp {
    Add,
    Update,
    Delete,
}

impl PlanOp {
    fn label(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Update => "update",
            Self::Delete => "delete",
        }
    }
}

struct Planned {
    op: PlanOp,
    path: PathBuf,
    rel: String,
    after: Option<String>,
    change: Option<lines::Changed>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineKind {
    Context,
    Remove,
    Add,
}

#[derive(Clone, Debug)]
struct PatchLine {
    kind: LineKind,
    text: String,
}

#[derive(Clone, Debug, Default)]
struct Hunk {
    lines: Vec<PatchLine>,
}

impl Hunk {
    fn old_lines(&self) -> Vec<&str> {
        self.lines
            .iter()
            .filter(|line| line.kind != LineKind::Add)
            .map(|line| line.text.as_str())
            .collect()
    }

    fn new_lines(&self) -> Vec<&str> {
        self.lines
            .iter()
            .filter(|line| line.kind != LineKind::Remove)
            .map(|line| line.text.as_str())
            .collect()
    }

    fn changes_anything(&self) -> bool {
        self.lines.iter().any(|line| line.kind != LineKind::Context)
    }
}

enum FileOp {
    Add { path: String, lines: Vec<String> },
    Update { path: String, hunks: Vec<Hunk> },
    Delete { path: String },
}

impl Tool for FsApplyPatch {
    fn spec(&self) -> hearth_llm::ToolSpec {
        hearth_llm::ToolSpec {
            name: "fs_apply_patch".into(),
            description: "Apply a Codex-style patch to one or more UTF-8 text files in the workspace. The patch is parsed and every hunk is applied in memory before any file is written: a bad path, a missing file, a non-UTF-8 file, or a hunk that does not match changes nothing. The write phase is sequential, not a cross-file transaction; an I/O failure after earlier files were written is reported as partial. Use this for coordinated, multi-file edits; use fs_edit for one exact replacement and fs_write to create or replace a whole file.\n\nFormat:\n*** Begin Patch\n*** Add File: path\n+new line\n*** Update File: path\n@@\n context line\n-old line\n+new line\n*** Delete File: path\n*** End Patch\n\nEvery path must stay inside the workspace. An update hunk must contain at least one context or removed line so it can be located; use Add File for a new file. Example: {\"patch\":\"*** Begin Patch\\n*** Update File: src/main.rs\\n@@\\n-return nil\\n+return Ok(())\\n*** End Patch\"}".into(),
            schema: json!({
                "type":"object",
                "properties":{
                    "patch":{"type":"string","description":"Whole patch text, beginning with *** Begin Patch and ending with *** End Patch. Max 16 MiB."}
                },
                "required":["patch"],
                "additionalProperties":false
            }),
        }
    }

    fn call(&self, call: Call) -> ToolResult {
        let args: ApplyArgs = match decode_args(&call) {
            Ok(args) => args,
            Err(result) => return result,
        };
        if args.patch.trim().is_empty() {
            return ToolResult::error(
                ERR_BAD_ARGS,
                "fs_apply_patch: patch is empty; pass a whole *** Begin Patch ... *** End Patch text",
            );
        }
        if args.patch.len() > MAX_PATCH_BYTES {
            return ToolResult::error(
                ERR_BAD_ARGS,
                format!(
                    "fs_apply_patch: patch is {} bytes, above the {} byte limit; split it into smaller patches",
                    args.patch.len(),
                    MAX_PATCH_BYTES
                ),
            );
        }
        let ops = match parse_patch(&args.patch) {
            Ok(ops) => ops,
            Err(err) => {
                return ToolResult::error(ERR_BAD_ARGS, format!("fs_apply_patch: {err}"));
            }
        };

        let mut plans = Vec::with_capacity(ops.len());
        let mut seen = BTreeSet::new();
        for op in ops {
            let planned = match plan(call.clone(), op) {
                Ok(planned) => planned,
                Err(result) => return result,
            };
            let key = path_key(&planned.path);
            if !seen.insert(key) {
                return ToolResult::error(
                    ERR_BAD_ARGS,
                    format!(
                        "fs_apply_patch: path {:?} appears more than once; one patch may change a path only once",
                        planned.rel
                    ),
                );
            }
            plans.push(planned);
        }

        let checkpoint_paths: Vec<String> =
            plans.iter().map(|planned| planned.rel.clone()).collect();
        let checkpoint = match checkpoint::before_write(
            &call.workspace,
            &checkpoint_paths,
            "fs_apply_patch",
        ) {
            Ok(checkpoint) => checkpoint,
            Err(error) => {
                return ToolResult::error(
                    error.code(),
                    format!(
                        "fs_apply_patch: could not create a checkpoint before changing {} file(s): {error}; nothing was written",
                        plans.len()
                    ),
                )
            }
        };

        let mut written = Vec::new();
        for planned in &plans {
            if let Err(err) = write_plan(planned) {
                let partial = if written.is_empty() {
                    String::new()
                } else {
                    format!(
                        "; files already changed: {}; the patch is partial, not atomic",
                        written.join(", ")
                    )
                };
                return ToolResult::error(
                    CODE_IO_ERROR,
                    format!(
                        "fs_apply_patch: could not {} {:?}: {err}{partial}",
                        planned.op.label(),
                        planned.rel
                    ),
                )
                .with_meta("partial", json!(!written.is_empty()))
                .with_meta("written", json!(written));
            }
            written.push(planned.rel.clone());
        }

        let mut added = 0usize;
        let mut removed = 0usize;
        let mut files = Vec::new();
        for planned in &plans {
            if let Some(change) = &planned.change {
                added += change.added;
                removed += change.removed;
            }
            let mut row = json!({
                "path": planned.rel,
                "change": planned.op.label(),
            });
            if let Some(change) = &planned.change {
                row["lines"] = change.to_json();
            }
            files.push(row);
        }
        let mut output = format!(
            "applied patch: {} file(s), +{} -{}\n",
            plans.len(),
            added,
            removed
        );
        for planned in &plans {
            let change = planned.change.as_ref();
            output.push_str(&format!(
                "{} {} (+{} -{})\n",
                planned.op.label().to_uppercase(),
                planned.rel,
                change.map(|change| change.added).unwrap_or(0),
                change.map(|change| change.removed).unwrap_or(0)
            ));
        }
        let mut result = ToolResult::ok(output)
            .with_meta("files", json!(files))
            .with_meta("added", json!(added))
            .with_meta("removed", json!(removed))
            .with_meta("checkpoint", json!(checkpoint.id));
        if plans.len() == 1 {
            result = result.with_meta("path", json!(plans[0].rel));
        }
        result
    }
}

fn parse_patch(text: &str) -> std::result::Result<Vec<FileOp>, String> {
    let normalized = text.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let first = lines
        .iter()
        .position(|line| !line.trim().is_empty())
        .ok_or_else(|| "patch is empty".to_string())?;
    if lines[first].trim() != BEGIN_PATCH {
        return Err(format!(
            "patch line {}: expected {:?}, got {:?}",
            first + 1,
            BEGIN_PATCH,
            lines[first]
        ));
    }
    let last = lines
        .iter()
        .rposition(|line| !line.trim().is_empty())
        .ok_or_else(|| "patch has no closing *** End Patch".to_string())?;
    if lines[last].trim() != END_PATCH {
        return Err(format!(
            "patch line {}: expected {:?}, got {:?}",
            last + 1,
            END_PATCH,
            lines[last]
        ));
    }

    let mut ops = Vec::new();
    let mut index = first + 1;
    while index < last {
        if lines[index].trim().is_empty() {
            index += 1;
            continue;
        }
        let end = section_end(&lines, index + 1, last);
        if let Some(path) = lines[index].strip_prefix(ADD_FILE) {
            let path = patch_path(path, index)?;
            let body = &lines[index + 1..end];
            let body = trim_trailing_blank(body);
            let mut content = Vec::new();
            for (offset, line) in body.iter().enumerate() {
                let Some(text) = line.strip_prefix('+') else {
                    return Err(format!(
                        "patch line {}: an Add File body line must start with '+', got {:?}",
                        index + 2 + offset,
                        line
                    ));
                };
                content.push(text.to_string());
            }
            ops.push(FileOp::Add {
                path,
                lines: content,
            });
        } else if let Some(path) = lines[index].strip_prefix(UPDATE_FILE) {
            let path = patch_path(path, index)?;
            let body = &lines[index + 1..end];
            let hunks = parse_hunks(body, index + 1)?;
            ops.push(FileOp::Update { path, hunks });
        } else if let Some(path) = lines[index].strip_prefix(DELETE_FILE) {
            let path = patch_path(path, index)?;
            for (offset, line) in lines[index + 1..end].iter().enumerate() {
                if !line.trim().is_empty() {
                    return Err(format!(
                        "patch line {}: Delete File takes no body, got {:?}",
                        index + 2 + offset,
                        line
                    ));
                }
            }
            ops.push(FileOp::Delete { path });
        } else if lines[index].starts_with("*** ") {
            return Err(format!(
                "patch line {}: unsupported directive {:?}; supported directives are Add File, Update File and Delete File",
                index + 1,
                lines[index]
            ));
        } else {
            return Err(format!(
                "patch line {}: expected a file directive, got {:?}",
                index + 1,
                lines[index]
            ));
        }
        index = end;
    }
    if ops.is_empty() {
        return Err("patch contains no Add File, Update File or Delete File".to_string());
    }
    Ok(ops)
}

fn section_end(lines: &[&str], start: usize, last: usize) -> usize {
    for (index, line) in lines.iter().enumerate().take(last).skip(start) {
        if line.starts_with("*** ") {
            return index;
        }
    }
    last
}

fn trim_trailing_blank<'a>(lines: &'a [&'a str]) -> &'a [&'a str] {
    let mut end = lines.len();
    while end > 0 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    &lines[..end]
}

fn patch_path(raw: &str, index: usize) -> std::result::Result<String, String> {
    let path = raw.trim();
    if path.is_empty() {
        return Err(format!("patch line {}: file path is empty", index + 1));
    }
    if path.contains('\0') {
        return Err(format!("patch line {}: file path contains NUL", index + 1));
    }
    Ok(path.to_string())
}

fn parse_hunks(lines: &[&str], base_line: usize) -> std::result::Result<Vec<Hunk>, String> {
    let mut hunks = Vec::new();
    let mut current: Option<Hunk> = None;
    for (offset, line) in lines.iter().enumerate() {
        if line.starts_with("@@") {
            if let Some(hunk) = current.take() {
                push_hunk(&mut hunks, hunk, base_line + offset)?;
            }
            current = Some(Hunk::default());
            continue;
        }
        let (kind, text) = if let Some(text) = line.strip_prefix(' ') {
            (LineKind::Context, text)
        } else if let Some(text) = line.strip_prefix('-') {
            (LineKind::Remove, text)
        } else if let Some(text) = line.strip_prefix('+') {
            (LineKind::Add, text)
        } else if line.is_empty() {
            (LineKind::Context, "")
        } else {
            return Err(format!(
                "patch line {}: an update body line must start with ' ', '-' or '+', got {:?}",
                base_line + offset,
                line
            ));
        };
        current
            .get_or_insert_with(Hunk::default)
            .lines
            .push(PatchLine {
                kind,
                text: text.to_string(),
            });
    }
    if let Some(hunk) = current {
        push_hunk(&mut hunks, hunk, base_line + lines.len())?;
    }
    if hunks.is_empty() {
        return Err("Update File has no hunks".to_string());
    }
    Ok(hunks)
}

fn push_hunk(hunks: &mut Vec<Hunk>, hunk: Hunk, line: usize) -> std::result::Result<(), String> {
    if hunk.lines.is_empty() {
        return Err(format!("patch line {line}: empty @@ hunk"));
    }
    if !hunk.changes_anything() {
        return Err(format!(
            "patch line {line}: hunk has only context lines; it changes nothing"
        ));
    }
    hunks.push(hunk);
    Ok(())
}

fn plan(call: Call, op: FileOp) -> std::result::Result<Planned, ToolResult> {
    let (op, raw_path, after, change) = match op {
        FileOp::Add { path, lines } => {
            let absolute = resolve(&call, &path)?;
            if absolute.exists() {
                return Err(ToolResult::error(
                    ERR_BAD_ARGS,
                    format!("fs_apply_patch: Add File {path:?} already exists; use Update File"),
                ));
            }
            let content = join_text(&lines, false, !lines.is_empty());
            let change = lines::changed("", &content);
            (PlanOp::Add, path, Some(content), change)
        }
        FileOp::Update { path, hunks } => {
            let absolute = resolve(&call, &path)?;
            let before = read_text(&absolute, &path)?;
            let after = apply_hunks(&before, &hunks).map_err(|err| bad_hunk(&path, err))?;
            let change = lines::changed(&before, &after);
            (PlanOp::Update, path, Some(after), change)
        }
        FileOp::Delete { path } => {
            let absolute = resolve(&call, &path)?;
            let before = read_text(&absolute, &path)?;
            let change = lines::changed(&before, "");
            (PlanOp::Delete, path, None, change)
        }
    };
    let path = resolve(&call, &raw_path)?;
    let rel = fs_tool::display_path(&call, &path);
    Ok(Planned {
        op,
        path,
        rel,
        after,
        change,
    })
}

fn bad_hunk(path: &str, err: String) -> ToolResult {
    ToolResult::error(
        ERR_BAD_ARGS,
        format!("fs_apply_patch: {path:?}: {err}; nothing was written"),
    )
}

fn resolve(call: &Call, raw: &str) -> std::result::Result<PathBuf, ToolResult> {
    fs_tool::resolve_path(call, raw)
}

fn read_text(path: &Path, rel: &str) -> std::result::Result<String, ToolResult> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(err) => return Err(read_error(rel, err)),
    };
    if metadata.is_dir() {
        return Err(ToolResult::error(
            CODE_NOT_FOUND,
            format!("fs_apply_patch: {rel:?} is a directory, not a file"),
        ));
    }
    if metadata.len() > MAX_FILE_BYTES {
        return Err(ToolResult::error(
            ERR_BAD_ARGS,
            format!(
                "fs_apply_patch: {rel:?} is {} bytes, above the {} byte text-file limit",
                metadata.len(),
                MAX_FILE_BYTES
            ),
        ));
    }
    let raw = match fs::read(path) {
        Ok(raw) => raw,
        Err(err) => return Err(read_error(rel, err)),
    };
    if raw.contains(&0) {
        return Err(ToolResult::error(
            ERR_BAD_ARGS,
            format!("fs_apply_patch: {rel:?} is a binary file; refusing to patch binary data"),
        ));
    }
    String::from_utf8(raw).map_err(|_| {
        ToolResult::error(
            ERR_BAD_ARGS,
            format!("fs_apply_patch: {rel:?} is not valid UTF-8 text; refusing to patch it"),
        )
    })
}

fn read_error(rel: &str, err: io::Error) -> ToolResult {
    let code = match err.kind() {
        io::ErrorKind::NotFound => CODE_NOT_FOUND,
        _ => CODE_IO_ERROR,
    };
    ToolResult::error(
        code,
        format!("fs_apply_patch: could not read {rel:?}: {err}; nothing was written"),
    )
}

fn write_plan(planned: &Planned) -> io::Result<()> {
    match planned.op {
        PlanOp::Add => {
            if let Some(parent) = planned.path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&planned.path, planned.after.as_deref().unwrap_or_default())
        }
        PlanOp::Update => {
            #[cfg(unix)]
            let permissions = fs::metadata(&planned.path)?.permissions();
            #[cfg(not(unix))]
            let _ = fs::metadata(&planned.path)?;
            fs::write(&planned.path, planned.after.as_deref().unwrap_or_default())?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(
                    &planned.path,
                    fs::Permissions::from_mode(permissions.mode()),
                );
            }
            Ok(())
        }
        PlanOp::Delete => fs::remove_file(&planned.path),
    }
}

fn path_key(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text.into_owned()
    }
}

fn apply_hunks(before: &str, hunks: &[Hunk]) -> std::result::Result<String, String> {
    let (mut file_lines, crlf, final_newline) = split_text(before);
    let mut cursor = 0usize;
    for (index, hunk) in hunks.iter().enumerate() {
        let old = hunk.old_lines();
        let new = hunk.new_lines();
        if old.is_empty() {
            return Err(format!(
                "hunk {} has no context or removed line; an insertion needs a context line so it can be located",
                index + 1
            ));
        }
        let start = find_lines(&file_lines, &old, cursor).ok_or_else(|| {
            format!(
                "hunk {} does not match the file, or occurs before the previous hunk; re-read the file and copy the exact context lines",
                index + 1
            )
        })?;
        file_lines.splice(
            start..start + old.len(),
            new.iter().map(|line| (*line).to_string()),
        );
        cursor = start + new.len();
    }
    Ok(join_text(&file_lines, crlf, final_newline))
}

fn find_lines(haystack: &[String], needle: &[&str], from: usize) -> Option<usize> {
    if needle.is_empty() || from > haystack.len() {
        return None;
    }
    (from..=haystack.len().saturating_sub(needle.len())).find(|start| {
        needle
            .iter()
            .enumerate()
            .all(|(offset, line)| haystack[start + offset] == *line)
    })
}

fn split_text(text: &str) -> (Vec<String>, bool, bool) {
    if text.is_empty() {
        return (Vec::new(), false, false);
    }
    let crlf = text.contains("\r\n");
    let final_newline = text.ends_with('\n');
    let mut lines: Vec<String> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line).to_string())
        .collect();
    if final_newline {
        lines.pop();
    }
    (lines, crlf, final_newline)
}

fn join_text(lines: &[String], crlf: bool, final_newline: bool) -> String {
    let eol = if crlf { "\r\n" } else { "\n" };
    let mut out = lines.join(eol);
    if final_newline {
        out.push_str(eol);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::CODE_OUTSIDE_WORKSPACE;
    use serde_json::Value;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hearth-patch-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    fn call(dir: &Path, patch: &str) -> Call {
        Call {
            id: "patch-1".into(),
            name: "fs_apply_patch".into(),
            args: json!({"patch": patch}),
            workspace: dir.to_string_lossy().into_owned(),
            approved_escalation: false,
            deadline: None,
        }
    }

    #[test]
    fn a_patch_checkpoints_every_touched_path_and_restore_reverses_it() {
        use crate::builtin::checkpoint;
        let dir = scratch("checkpoint");
        fs::write(dir.join("old.txt"), "one\ntwo\n").expect("seed");
        fs::write(dir.join("gone.txt"), "bye\n").expect("seed");
        let patch = concat!(
            "*** Begin Patch\n",
            "*** Update File: old.txt\n",
            "@@\n",
            " one\n",
            "-two\n",
            "+TWO\n",
            "*** Add File: new.txt\n",
            "+hello\n",
            "*** Delete File: gone.txt\n",
            "*** End Patch"
        );
        let result = FsApplyPatch.call(call(&dir, patch));
        assert!(!result.is_error, "{}", result.output);
        let id = result.meta["checkpoint"]
            .as_str()
            .expect("checkpoint id")
            .to_string();
        assert_eq!(
            fs::read_to_string(dir.join("old.txt")).unwrap(),
            "one\nTWO\n"
        );
        assert!(dir.join("new.txt").exists());
        assert!(!dir.join("gone.txt").exists());

        let restore = checkpoint::CheckpointTool.call(Call {
            id: "restore-patch".into(),
            name: "checkpoint".into(),
            args: json!({"action": "restore", "id": id}),
            workspace: dir.to_string_lossy().into_owned(),
            approved_escalation: false,
            deadline: None,
        });
        assert!(!restore.is_error, "{}", restore.output);
        assert_eq!(
            fs::read_to_string(dir.join("old.txt")).unwrap(),
            "one\ntwo\n"
        );
        assert_eq!(fs::read_to_string(dir.join("gone.txt")).unwrap(), "bye\n");
        assert!(
            !dir.join("new.txt").exists(),
            "the added file must disappear"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn updates_adds_and_deletes_in_one_patch() {
        let dir = scratch("multi");
        fs::write(dir.join("old.txt"), "one\ntwo\nthree\n").expect("seed");
        fs::write(dir.join("gone.txt"), "bye\n").expect("seed");
        let patch = concat!(
            "*** Begin Patch\n",
            "*** Update File: old.txt\n",
            "@@\n",
            " one\n",
            "-two\n",
            "+TWO\n",
            " three\n",
            "*** Add File: sub/new.txt\n",
            "+hello\n",
            "+world\n",
            "*** Delete File: gone.txt\n",
            "*** End Patch"
        );
        let result = FsApplyPatch.call(call(&dir, patch));
        assert!(!result.is_error, "{}", result.output);
        assert_eq!(
            fs::read_to_string(dir.join("old.txt")).expect("old"),
            "one\nTWO\nthree\n"
        );
        assert_eq!(
            fs::read_to_string(dir.join("sub/new.txt")).expect("new"),
            "hello\nworld\n"
        );
        assert!(!dir.join("gone.txt").exists());
        assert_eq!(result.meta["added"], 3);
        assert_eq!(result.meta["removed"], 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bad_hunk_changes_nothing() {
        let dir = scratch("bad-hunk");
        fs::write(dir.join("a.txt"), "one\ntwo\n").expect("seed");
        let patch = "*** Begin Patch\n\
            *** Update File: a.txt\n\
            @@\n\
            -missing\n\
            +new\n\
            *** Add File: b.txt\n\
            +would have been written\n\
            *** End Patch";
        let result = FsApplyPatch.call(call(&dir, patch));
        assert!(result.is_error, "{}", result.output);
        assert_eq!(result.code, ERR_BAD_ARGS);
        assert_eq!(
            fs::read_to_string(dir.join("a.txt")).expect("a"),
            "one\ntwo\n"
        );
        assert!(!dir.join("b.txt").exists(), "preflight must not write");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn add_refuses_an_existing_file() {
        let dir = scratch("add-existing");
        fs::write(dir.join("a.txt"), "keep\n").expect("seed");
        let patch = "*** Begin Patch\n*** Add File: a.txt\n+replace\n*** End Patch";
        let result = FsApplyPatch.call(call(&dir, patch));
        assert!(result.is_error, "{}", result.output);
        assert_eq!(result.code, ERR_BAD_ARGS);
        assert_eq!(fs::read_to_string(dir.join("a.txt")).expect("a"), "keep\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn outside_path_is_refused_before_any_write() {
        let dir = scratch("outside");
        fs::write(dir.join("a.txt"), "one\n").expect("seed");
        let patch = "*** Begin Patch\n\
            *** Update File: a.txt\n\
            @@\n\
            -one\n\
            +ONE\n\
            *** Add File: ../outside.txt\n\
            +nope\n\
            *** End Patch";
        let result = FsApplyPatch.call(call(&dir, patch));
        assert!(result.is_error, "{}", result.output);
        assert_eq!(result.code, CODE_OUTSIDE_WORKSPACE);
        assert_eq!(fs::read_to_string(dir.join("a.txt")).expect("a"), "one\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn href_crlf_is_preserved() {
        let dir = scratch("crlf");
        fs::write(dir.join("a.txt"), "one\r\ntwo\r\n").expect("seed");
        let patch = "*** Begin Patch\n\
            *** Update File: a.txt\n\
            @@\n\
            -two\n\
            +TWO\n\
            *** End Patch";
        let result = FsApplyPatch.call(call(&dir, patch));
        assert!(!result.is_error, "{}", result.output);
        assert_eq!(
            fs::read_to_string(dir.join("a.txt")).expect("a"),
            "one\r\nTWO\r\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_patch_must_begin_and_end_with_the_markers() {
        let dir = scratch("markers");
        let result = FsApplyPatch.call(call(&dir, "*** Update File: a.txt\n*** End Patch"));
        assert_eq!(result.code, ERR_BAD_ARGS);
        assert!(result.output.contains("expected"), "{}", result.output);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_duplicate_path_is_refused() {
        let dir = scratch("duplicate");
        fs::write(dir.join("a.txt"), "one\n").expect("seed");
        let patch = "*** Begin Patch\n\
            *** Update File: a.txt\n\
            @@\n\
            -one\n\
            +ONE\n\
            *** Update File: ./a.txt\n\
            @@\n\
            -ONE\n\
            +one\n\
            *** End Patch";
        let result = FsApplyPatch.call(call(&dir, patch));
        assert!(result.is_error, "{}", result.output);
        assert_eq!(result.code, ERR_BAD_ARGS);
        assert_eq!(fs::read_to_string(dir.join("a.txt")).expect("a"), "one\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_delete_reports_removed_lines() {
        let dir = scratch("delete");
        fs::write(dir.join("a.txt"), "one\ntwo\n").expect("seed");
        let patch = "*** Begin Patch\n*** Delete File: a.txt\n*** End Patch";
        let result = FsApplyPatch.call(call(&dir, patch));
        assert!(!result.is_error, "{}", result.output);
        assert_eq!(result.meta["removed"], 2);
        assert_eq!(result.meta["files"][0]["change"], "delete");
        assert!(!dir.join("a.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_hunk_must_have_a_context_or_removed_line() {
        let dir = scratch("insert-no-context");
        fs::write(dir.join("a.txt"), "one\n").expect("seed");
        let patch = "*** Begin Patch\n\
            *** Update File: a.txt\n\
            @@\n\
            +two\n\
            *** End Patch";
        let result = FsApplyPatch.call(call(&dir, patch));
        assert!(result.is_error, "{}", result.output);
        assert_eq!(result.code, ERR_BAD_ARGS);
        assert_eq!(fs::read_to_string(dir.join("a.txt")).expect("a"), "one\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn output_shape_is_stable() {
        let dir = scratch("shape");
        fs::write(dir.join("a.txt"), "one\n").expect("seed");
        let patch = "*** Begin Patch\n\
            *** Update File: a.txt\n\
            @@\n\
            -one\n\
            +ONE\n\
            *** End Patch";
        let result = FsApplyPatch.call(call(&dir, patch));
        assert!(!result.is_error, "{}", result.output);
        let value = serde_json::to_value(&result.meta).expect("meta");
        assert_eq!(value["files"][0]["path"], "a.txt");
        assert_eq!(value["files"][0]["change"], "update");
        assert_eq!(value["files"][0]["lines"]["added"], 1);
        assert_eq!(value["files"][0]["lines"]["removed"], 1);
        let _: Value = value;
        let _ = fs::remove_dir_all(&dir);
    }
}
