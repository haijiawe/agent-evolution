//! Resolving the workbench (capability pack) a turn runs under.
//!
//! Two questions, answered in one place so `chat`, `web` and the capability
//! panel cannot disagree about them:
//!
//! 1. **Which packs exist?** The four built-ins are compiled into the binary and
//!    always reachable. The first configured root that scans non-empty overlays
//!    them by slug, so a user's own `coding` replaces the built-in one without
//!    removing `general`. A root that cannot be read is a note naming the path and
//!    the refusal: the operator wrote a pack and deserves to know it was refused,
//!    not to watch it silently disappear.
//! 2. **Which one is this session running?** The log says. `session/start` may
//!    carry `workbench`, and every `workbench/switch` after it wins over the one
//!    before, so the answer survives a restart with no second source of truth. A
//!    log that records none falls back to the process's default — the reader
//!    reports empty and the *process* decides (events-v1 §4.0.14).
//!
//! A log that exists but cannot be read is a refusal, not a fallback. Falling
//! back would hand the turn the default pack, and the default pack is the
//! unrestricted one: a session that recorded `writing` (no shell) would get its
//! shell back because its history was unreadable. That is the one direction this
//! must never fail in.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_evolution_config::Config;
use agent_evolution_workbench::Set;

/// The slug a process starts with when nothing else says otherwise.
///
/// A process default, deliberately not a reader default: a log written before
/// workbenches existed reads as empty, and only the process knows what it would
/// have started.
pub const DEFAULT_SLUG: &str = "general";

/// The packs this process can offer, plus what went wrong finding them.
pub struct Packs {
    pub set: Arc<Set>,
    pub notes: Vec<String>,
}

/// Built-ins overlaid by the first non-empty configured root.
pub fn load(cfg: &Config) -> Packs {
    let mut notes: Vec<String> = Vec::new();
    let mut set = match agent_evolution_workbench::builtin() {
        Ok(set) => set,
        Err(err) => {
            // Compiled-in packs can only fail if the tree itself is broken. Say
            // so rather than reporting an empty catalog, which would look like a
            // machine with no workbenches instead of a build with a bad pack.
            notes.push(format!(
                "workbench: built-in packs refused: {}",
                err.message()
            ));
            Set::empty()
        }
    };
    let roots: Vec<PathBuf> = cfg
        .workbench_roots()
        .iter()
        .map(|root| PathBuf::from(root.trim()))
        .filter(|root| !root.as_os_str().is_empty())
        .collect();
    for root in &roots {
        match agent_evolution_workbench::scan(root) {
            Ok(found) if !found.is_empty() => {
                set = set.overlay(found);
                break;
            }
            Ok(_) => {}
            Err(err) => notes.push(format!("workbench: {}: {}", root.display(), err.message())),
        }
    }
    Packs {
        set: Arc::new(set),
        notes,
    }
}

/// The slug in force for the session whose log is `log`.
///
/// Reads through a short-lived [`agent_evolution_session::Store`] and drops it before
/// returning, because the caller may be about to append through the server's own
/// handle: two handles on one log are two seq counters.
pub fn slug_in_force(log: &Path, fallback: &str) -> agent_evolution_core::Result<String> {
    if !log.exists() {
        // Nothing has been written yet, so nothing has been recorded yet.
        return Ok(fallback.to_string());
    }
    let store =
        agent_evolution_session::Store::open(log, agent_evolution_session::store::configured())?;
    let mut projection = agent_evolution_session::Projection::new();
    let read = store.read_from(1, |event| projection.apply(event));
    drop(store);
    read?;
    let snapshot = projection.into_snapshot();
    if snapshot.workbench.is_empty() {
        return Ok(fallback.to_string());
    }
    Ok(snapshot.workbench)
}

/// The approval mode in force for the session whose log is `log`.
///
/// Same fold as [`slug_in_force`], and the same refusal rule: a log that exists
/// but cannot be read is an error, never a fallback to the loosest mode.
pub fn approve_in_force(log: &Path, fallback: &str) -> agent_evolution_core::Result<String> {
    if !log.exists() {
        return Ok(fallback.to_string());
    }
    let store =
        agent_evolution_session::Store::open(log, agent_evolution_session::store::configured())?;
    let mut projection = agent_evolution_session::Projection::new();
    let read = store.read_from(1, |event| projection.apply(event));
    drop(store);
    read?;
    let snapshot = projection.into_snapshot();
    if snapshot.approve.is_empty() {
        return Ok(fallback.to_string());
    }
    Ok(snapshot.approve)
}

/// The catalog as the wire carries it.
///
/// The conversion lives here rather than in `agent-evolution-workbench` because that
/// crate is L1 and must not know the protocol; and rather than in the server
/// because reading packs needs a crate the server must not depend on. The prompt
/// body is deliberately absent: a browser picks a pack, it does not read the
/// instructions the model will be given.
pub fn infos(set: &Set) -> Vec<agent_evolution_protocol::WorkbenchInfo> {
    set.catalog()
        .into_iter()
        .map(|entry| agent_evolution_protocol::WorkbenchInfo {
            slug: entry.slug,
            name: entry.name,
            description: entry.description,
            emoji: entry.emoji,
            dock: entry.dock,
            tabs: entry.tabs,
            tools: entry.tools,
            deny: entry.deny,
            skills: entry.skills,
            experts: entry.experts,
            model: entry.model,
            builtin: entry.builtin,
            path: entry.path,
        })
        .collect()
}
