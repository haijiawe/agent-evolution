//! HTTP and WebSocket over the append-only session log.
//!
//! Layer L3. The public boundary between this crate and the runner is frozen in
//! [`api`]; W4 implements the server behind it. The Go oracle is
//! `forge-go/internal/server` and the wire contract is `docs/contracts/api.md`.

#![forbid(unsafe_op_in_unsafe_fn)]
// The frozen `api` boundary defines the runner factory as an inline
// `Option<Arc<dyn Fn(&str) -> Arc<dyn TurnRunner> + Send + Sync>>`. Reshaping
// that type into an alias would change the public contract, so allow Clippy's
// style lint at the crate root instead of touching the frozen file.
#![allow(clippy::type_complexity)]

/// Two folds of one session log for the browser: its current plan and what each
/// tool call actually did. Both handlers live in `server.rs`; this module owns
/// only the reading and the folding. Private for the same reason as `goal_route`:
/// wire shapes for routes, not part of this crate's boundary.
mod activity_route;
pub mod api;
pub mod capabilities;
/// Prompt and team control. Public because `agent-evolution-cli` implements the
/// process-spawning half and hands it to [`api::Options`].
pub mod control_route;
/// The last `agent-evolution verify` and `agent-evolution pr` reports recorded for one session.
/// Private: a wire shape for one route, not part of this crate's boundary.
mod delivery_route;
/// The environment report from `agent-evolution doctor`, produced by a CLI-installed
/// handle. Public because the trait is implemented outside this crate.
pub mod doctor_route;
/// One session's goal, folded from its log for `GET /api/sessions/{id}/goal`.
/// Private for the same reason as `teams`: a wire shape for one route, not
/// part of this crate's boundary.
mod goal_route;
/// One session's durable input queues, folded from `agent/inbox`. Private: a
/// wire shape for one route, not part of this crate's public boundary.
mod inbox_route;
/// The session index behind `agent-evolution index`, produced by a CLI-installed handle.
/// Public for the same reason as `doctor_route`.
pub mod index_route;
/// Workspace worktrees and pre-edit checkpoints. Public because `agent-evolution-cli`
/// implements the process-spawning half and hands it to [`api::Options`].
pub mod maintenance_route;
/// The cross-session memory store and the two routes over it. Public because
/// the model-facing `memory` tool in `agent-evolution-cli` must read and append the same
/// file; a tool with its own copy would be a second source of truth.
pub mod memory_route;
mod model_route;
/// The files the model handed over with `present`, read from the manifest the
/// tool appends to. Private for the same reason as `teams` and `goal_route`.
mod present_route;
/// The model line this process started with, as a snapshot the CLI builds.
/// Public because `agent-evolution-cli` fills these types before handing them to
/// [`api::Options`]; the HTTP layer only serialises them.
pub mod providers_route;
pub mod ratelimit;
/// The HTTP surface as a table, so `capabilities` can print it and a test can
/// walk it. Public: a client that wants to know what this build serves should
/// not have to read `server.rs`.
pub mod routes;
/// Scheduled tasks as a read-only wire value. Private like `teams` and
/// `present_route`: one route's shape, not part of this crate's boundary.
mod schedule_route;
/// Cross-session message search over every `sessions/*.jsonl`. Private for the
/// same reason as `teams`: it reads a format another crate owns, so the shape
/// here is one route's answer and not part of this crate's boundary.
mod search_route;
pub mod server;
/// The subagent tree of one session joined with each child's timing. Private:
/// a wire shape for one route, not part of this crate's boundary.
mod subagent_route;
/// Reads the boards `agent-evolution team run` leaves in the data dir. Private: it is
/// a wire shape for one route, not part of this crate's public boundary.
mod teams;
mod usage_route;
/// The workspace a session was started in: list, read, diff, search, save and
/// revert. Public because `agent-evolution web --ssh-fs` implements
/// [`workspace_route::WorkspaceBackend`] in the CLI and hands it to
/// [`api::Options`]; the local functions stay here so a server without that
/// backend behaves exactly as before.
pub mod workspace_route;
/// The hand-written RFC 6455 frame layer. Private: only `server.rs` speaks it,
/// and the handshake remains with the `Server` state that accepts the socket.
mod ws;

pub use api::{
    CancelToken, DeltaSink, EventWriter, Options, StaticSource, SteeringSource, TurnContext,
    TurnRunner,
};
pub use capabilities::{Entry, Report};
pub use providers_route::{
    Account as ProviderAccount, Admin, AdminError, AdminErrorKind, AdminHandle, KeyRequest,
    Line as ProviderLine, Mutation, OAuthRequest, OAuthStart, OAuthStatus,
    Report as ProviderReport, Route as ProviderRoute, SelectRequest,
};
pub use ratelimit::{RateLimit, RateLimiter};
pub use routes::{Route, ROUTES};
pub use server::{OpenTurn, Server, WS_SUBPROTOCOL};
