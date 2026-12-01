//! Host-owned system prompt composition: project instructions plus the
//! memory notebook that lives beside the server routes.
//!
//! This stays in `hearth-cli` because it reads the CLI's project-instruction
//! files and the server-owned memory storage. The reusable runtime keeps only
//! the pure workbench composition in `hearth_runtime::wiring::system_for`.

use std::path::Path;

use hearth_agent::untrusted::TRUST_RULE;
use hearth_protocol::memory_scope;
use hearth_server::memory_route;

/// The system prompt with the repository's standing instructions and the
/// memories the model is allowed to see.
///
/// `AGENTS.md` (or `CLAUDE.md` when that is the only one present) is read from
/// the workspace and appended before memory. It is a file, so this function is
/// not pure; the read is bounded, skips symlinks, and a missing or unreadable
/// file appends nothing. The memory file is shared with the UI; reading it here
/// is what makes "remember" more than a notebook. The injection is bounded (the
/// newest entries win) because an unbounded notebook would grow every request
/// forever. A read failure appends nothing: a broken convenience is not a
/// reason to refuse the turn.
pub fn system_with_memory(
    pack: Option<&hearth_workbench::Workbench>,
    base: &str,
    data_dir: &Path,
    workspace: &str,
) -> String {
    system_with_memory_query(pack, base, data_dir, workspace, "")
}

/// The same block, with memory ranked against the current user prompt before
/// the 2,000-character budget is spent. An empty query keeps the old
/// newest-first behaviour, which is what a background or resumed turn without a
/// prompt should get.
pub fn system_with_memory_query(
    pack: Option<&hearth_workbench::Workbench>,
    base: &str,
    data_dir: &Path,
    workspace: &str,
    query: &str,
) -> String {
    let mut out = hearth_runtime::wiring::system_for(pack, base);
    out.push_str("\n\n");
    out.push_str(TRUST_RULE);
    if let Some(project) = crate::instructions::block_all(workspace) {
        out.push_str(&project);
    }
    let mut entries = Vec::new();
    for (scope, workspace) in [
        (memory_scope::PROJECT, workspace),
        (memory_scope::GLOBAL, ""),
    ] {
        if let Ok(list) = memory_route::report(data_dir, scope, workspace) {
            entries.extend(list.entries);
        }
    }
    entries.sort_by_key(|entry| entry.seq);
    if !query.trim().is_empty() {
        crate::memory_tool::rank(&mut entries, query);
    }
    let mut lines = Vec::new();
    let mut budget = 2000usize;
    for entry in entries.iter() {
        let text = entry.text.trim();
        if text.is_empty() {
            continue;
        }
        let line = format!("- [{}] {}", entry.scope, text);
        if line.chars().count() > budget {
            break;
        }
        budget -= line.chars().count();
        lines.push(line);
    }
    if !lines.is_empty() {
        out.push_str("\n\n<!-- memory -->\n\n## Remembered facts\n\n");
        out.push_str(&lines.join("\n"));
        out.push_str(
            "\n\nUse the `memory` tool to recall more, remember a new fact, or forget one.",
        );
    }
    out
}
