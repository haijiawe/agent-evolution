//! Session list, detail, event window, fork, archive, delete, and rename routes.

use super::*;
use hearth_goal::{Goal, Status, StopReason};

/// The three goal routes share one translation from a log problem to a status:
/// a missing log is 404, an unreadable one is 500. Two routes disagreeing about
/// whether a session exists is worse than agreeing about an empty file.
fn goal_failure(problem: crate::goal_route::Problem) -> ApiFailure {
    match problem {
        crate::goal_route::Problem::NotFound => {
            ApiFailure::new(404, code::NOT_FOUND, "no such session")
        }
        crate::goal_route::Problem::Read => ApiFailure::new(
            500,
            code::LOG_READ_FAILED,
            "the session log could not be read",
        ),
    }
}

/// The schedule routes distinguish the same three outcomes as the goal routes:
/// missing (404), a request the registry refuses (422/409), and a registry
/// that could not be read or written (500). A corrupted file must not look
/// like "nothing is scheduled".
fn schedule_failure(problem: crate::schedule_route::Problem) -> ApiFailure {
    match problem {
        crate::schedule_route::Problem::NotFound => {
            ApiFailure::new(404, code::NOT_FOUND, "no such scheduled task")
        }
        crate::schedule_route::Problem::Invalid(message) => {
            ApiFailure::new(422, code::UNPROCESSABLE, message)
        }
        crate::schedule_route::Problem::Conflict(message) => {
            ApiFailure::new(409, code::CONFLICT, message)
        }
        crate::schedule_route::Problem::Read(message) => ApiFailure::new(
            500,
            code::INTERNAL,
            format!("the schedule registry could not be read or written: {message}"),
        ),
    }
}

impl Server {
    pub(super) fn fold_session(&self, id: &str) -> std::result::Result<SessionState, FoldError> {
        if !valid_session_id(id) {
            return Err(FoldError::NotFound);
        }
        let path = self.session_path(id);
        let metadata = fs::metadata(&path).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                FoldError::NotFound
            } else {
                FoldError::Read
            }
        })?;
        if !metadata.is_file() {
            return Err(FoldError::NotFound);
        }
        let len = metadata.len();
        let modified = metadata.modified().ok();
        if let Some(cached) = lock_states(&self.shared.states).get(id) {
            if cached.len == len && cached.modified == modified {
                return Ok(cached.state.clone());
            }
        }
        let read_path = path.clone();
        let mut state = SessionState {
            renamed_to: None,
            archived: false,
            id: id.to_string(),
            path,
            title: None,
            created_at: 0,
            updated_at: 0,
            last_seq: 0,
            model: String::new(),
            workbench: String::new(),
            workspace: String::new(),
            turns: 0,
            max_turn: 0,
            turn_open: false,
            running: 0,
            ended: false,
            end_reason: String::new(),
            pending: HashMap::new(),
            answered: HashSet::new(),
            idem: HashMap::new(),
        };
        let mut saw_event = false;
        visit_values(&read_path, |value| {
            // The version gate already ran in `visit_values`. A record whose
            // payload does not fit the v1 envelope is data this reader does not
            // understand, so skip it; a version mismatch has already failed the
            // whole file and never reaches this loop.
            let event = match Event::from_value(value) {
                Ok(event) => event,
                Err(error) if error.kind() == ErrorKind::Invalid => return Ok(()),
                Err(error) => return Err(error),
            };
            if event.seq == 0 {
                return Ok(());
            }
            saw_event = true;
            state.apply(&event);
            Ok(())
        })
        .map_err(|error| {
            if error.kind() == ErrorKind::UnsupportedVersion {
                FoldError::UnsupportedVersion
            } else {
                FoldError::Read
            }
        })?;
        if !saw_event {
            return Err(FoldError::NotFound);
        }
        if state.created_at == 0 {
            state.created_at = now_millis();
        }
        if state.updated_at == 0 {
            state.updated_at = state.created_at;
        }
        // A writer outside this process can append between the metadata read
        // and `visit_values`. Only cache a state that still corresponds to the
        // same length/mtime we measured; otherwise leave the next reader to
        // fold again instead of trusting a half-updated view.
        if let Ok(after) = fs::metadata(&state.path) {
            if after.len() == len && after.modified().ok() == modified {
                lock_states(&self.shared.states).insert(
                    id.to_string(),
                    CachedSession {
                        state: state.clone(),
                        len,
                        modified,
                    },
                );
            }
        }
        Ok(state)
    }

    pub(super) fn session_path(&self, id: &str) -> PathBuf {
        self.shared.log_dir.join(format!("{id}.jsonl"))
    }

    pub(super) fn list_sessions(&self) -> std::result::Result<Vec<SessionState>, FoldError> {
        let entries = match fs::read_dir(&self.shared.log_dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(_) => return Err(FoldError::Read),
        };
        let mut out = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(id) = name.strip_suffix(".jsonl") else {
                continue;
            };
            if !valid_session_id(id) {
                continue;
            }
            match self.fold_session(id) {
                Ok(state) => out.push(state),
                // A valid id whose log is empty is not a session yet; skip it.
                Err(FoldError::NotFound) => continue,
                // A future log is an error for the whole list, not a row to
                // silently omit: the caller would otherwise see a shorter list
                // and no reason to distrust it.
                Err(error) => return Err(error),
            }
        }
        out.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(out)
    }

    /// The snapshot `GET /api/capabilities` answers with.
    ///
    /// Two of its three vocabulary sections are filled here rather than by the
    /// caller, because this crate is where they live: the event types are
    /// `hearth_core::EventType::ALL` and the routes are [`crate::ROUTES`]. A
    /// caller that had to remember them would eventually not, and the panel
    /// would say "0 event types" on a build that writes thirty-three — which
    /// reads as "this build is broken", not "someone forgot a line".
    ///
    /// `tools` is *not* filled here: listing them means building the tool
    /// objects, and `hearth-tool` is a layer above this one. Whoever wired the
    /// tools is the only party that knows what it registered.
    pub(super) fn capability_report(&self) -> crate::capabilities::Report {
        let mut report = self.shared.options.capabilities.clone();
        report.events = hearth_core::EventType::ALL
            .iter()
            .map(|typ| typ.as_str().to_string())
            .collect();
        report.routes = crate::routes::entries();
        report
    }

    pub(super) fn handle_api(&self, request: &Request, segments: &[&str]) -> ApiResult<Response> {
        // Not under `/sessions`: this describes the process, not one log. It is
        // a GET only, and it answers from an in-memory snapshot -- no plugin
        // process, no filesystem walk, nothing on the request path.
        if segments.len() == 1 && segments[0] == "capabilities" {
            return match request.method.as_str() {
                "GET" => Ok(Response::json(200, &self.capability_report())),
                _ => Err(method_not_allowed("GET")),
            };
        }
        // A window on what `hearth team run` left behind: two GETs that read
        // files and start nothing. It sits beside `capabilities` for the same
        // reason -- it describes the machine, not one session log -- and it
        // answers on a machine that has never run a team, because "no boards"
        // is a fact and not an error.
        if segments.first().copied() == Some("teams") {
            return match segments.len() {
                1 => match request.method.as_str() {
                    "GET" => Ok(Response::json(200, &self.team_boards()?)),
                    _ => Err(method_not_allowed("GET")),
                },
                2 => match request.method.as_str() {
                    "GET" => self.handle_team_board(segments[1]),
                    _ => Err(method_not_allowed("GET")),
                },
                _ => Err(ApiFailure::new(404, code::NOT_FOUND, "no such endpoint")),
            };
        }
        // The read side of `present`: the tool hands the operator a path, and
        // this is the only thing that turns the manifest into something openable.
        // A GET that reads one file and starts nothing, beside `teams` for the
        // same reason -- it describes the machine, not one session log -- and it
        // answers on a box that has never presented anything, because "nothing
        // has been handed over" is a fact and not an error.
        // The packs this process can run. Beside `capabilities` for the same
        // reason: it describes the machine, not one log, and it answers from the
        // options the CLI filled in — no directory walk on the request path.
        if segments.len() == 1 && segments[0] == "workbenches" {
            return match request.method.as_str() {
                "GET" => Ok(Response::json(
                    200,
                    &hearth_protocol::WorkbenchCatalog {
                        workbenches: self.shared.options.workbenches.clone(),
                    },
                )),
                _ => Err(method_not_allowed("GET")),
            };
        }
        // Scheduled tasks: what `hearth schedule add` recorded, plus each rule's
        // next occurrence. Beside `teams` and `presents` for the same reason --
        // it describes the machine, not one session log -- and it answers on a
        // box that has never scheduled anything, because "no tasks" is a fact.
        // It does not tick: the CLI owns delivery, and a GET that opened a turn
        // would be a scheduler nobody asked for.
        if segments.first().copied() == Some("schedules") {
            let data_dir = self.shared.options.data_dir.clone();
            return match (segments.len(), request.method.as_str()) {
                (1, "GET") => Ok(Response::json(
                    200,
                    &crate::schedule_route::report(&data_dir, now_millis()),
                )),
                (1, "POST") => {
                    self.prepare_post(request)?;
                    let body: crate::schedule_route::AddRequest =
                        self.parse_json(request)?.ok_or_else(|| {
                            ApiFailure::new(
                                422,
                                code::UNPROCESSABLE,
                                "a scheduled task needs a rule and a prompt",
                            )
                        })?;
                    crate::schedule_route::add(&data_dir, &body, now_millis())
                        .map(|report| Response::json(201, &report))
                        .map_err(schedule_failure)
                }
                (2, "DELETE") => {
                    crate::schedule_route::remove(&data_dir, segments[1], now_millis())
                        .map(|report| Response::json(200, &report))
                        .map_err(schedule_failure)
                }
                (1, _) => Err(method_not_allowed("GET, POST")),
                (2, _) => Err(method_not_allowed("DELETE")),
                _ => Err(ApiFailure::new(404, code::NOT_FOUND, "no such endpoint")),
            };
        }
        if segments.len() == 1 && segments[0] == "presents" {
            return match request.method.as_str() {
                "GET" => Ok(Response::json(
                    200,
                    &crate::present_route::Report::read(&self.shared.options.data_dir),
                )),
                _ => Err(method_not_allowed("GET")),
            };
        }
        // 记忆：跨会话、跨重启的那些「值得记住的事」。它和 `teams`/`schedules` 一样
        // 描述的是这台机器而不是某一条会话日志，所以它必须在 `sessions` 的分派之前
        // 接住自己 —— 否则 `/api/memory` 会掉进下面那句「不是 sessions 就 404」。
        //
        // 三条路由写在同一处，因为它们共用一套错误映射：读坏了是 500（绝不是空列表），
        // 请求不成立是 422 且一行不写，忘记一个不存在的 id 是 404 且一行不写。
        if segments.first().copied() == Some("memory") {
            let data_dir = self.shared.options.data_dir.clone();
            return match (segments.len(), request.method.as_str()) {
                (1, "GET") => {
                    let scope = request
                        .query("scope")
                        .unwrap_or(hearth_protocol::memory_scope::GLOBAL);
                    let workspace = request.query("workspace").unwrap_or("");
                    crate::memory_route::report(&data_dir, scope, workspace)
                        .map(|report| Response::json(200, &report))
                        .map_err(memory_failure)
                }
                (1, "POST") => {
                    self.prepare_post(request)?;
                    let body: MemoryRememberRequest =
                        self.parse_json(request)?.ok_or_else(|| {
                            ApiFailure::new(422, code::UNPROCESSABLE, "a memory needs a text")
                        })?;
                    // 整个「读最后一行 → 追加一行」在 memory 自己的 sidecar 锁下面：
                    // 没有它，两个并发 POST 会读到同一个 last_seq，写出两行 seq 相同的
                    // 记录，而 seq 稠密正是这份文件能被折叠的前提。
                    crate::memory_route::remember(
                        &data_dir,
                        &body.scope,
                        &body.workspace,
                        &body.text,
                        now_millis(),
                    )
                    .map(|entry| Response::json(201, &entry))
                    .map_err(memory_failure)
                }
                (2, "POST") if segments[1] == "forget" => {
                    self.prepare_post(request)?;
                    let body: MemoryForgetRequest = self.parse_json(request)?.ok_or_else(|| {
                        ApiFailure::new(
                            422,
                            code::UNPROCESSABLE,
                            "which memory should be forgotten?",
                        )
                    })?;
                    crate::memory_route::forget(&data_dir, &body.id, now_millis())
                        .map(|row| Response::json(200, &row))
                        .map_err(memory_failure)
                }
                (1, _) => Err(method_not_allowed("GET, POST")),
                (2, _) => Err(method_not_allowed("POST")),
                _ => Err(ApiFailure::new(404, code::NOT_FOUND, "no such endpoint")),
            };
        }
        // 跨会话消息检索：在所有会话日志里找含查询文本的 user/assistant 消息。
        // 它和 `teams`/`schedules`/`memory` 一样描述的是这台机器而不是某一条会话日志，
        // 所以必须在下面那句「不是 sessions 就 404」之前接住自己 —— 否则
        // `/api/search` 会被当成一个会话 id 的子路径，回的 404 看起来像路由不存在。
        //
        // 只读：不追加事件、不建目录、不建索引、不起进程，空数据目录上照样能答。
        // 空查询是 400 而不是「全部命中」：空串匹配每一行，那不是人在搜索框里想要的。
        if segments.len() == 1 && segments[0] == "search" {
            if request.method != "GET" {
                return Err(method_not_allowed("GET"));
            }
            let query = request.query("q").unwrap_or("").trim();
            if query.is_empty() {
                return Err(ApiFailure::new(
                    400,
                    code::BAD_REQUEST,
                    "the q parameter is required: an empty query matches every message",
                ));
            }
            // 默认 20、上限 100：一次搜索是给人看的，不是导出。
            let limit = parse_positive(
                request.query("limit"),
                SEARCH_LIMIT_DEFAULT,
                SEARCH_LIMIT_MAX,
                "limit must be a positive integer",
            )?;
            return crate::search_route::search(&self.shared.options.data_dir, query, limit)
                .map(|report| Response::json(200, &report))
                .map_err(|error| {
                    // 读坏了就是 500，绝不是空列表：空列表只意味着「确实没有」。
                    ApiFailure::new(
                        500,
                        code::LOG_READ_FAILED,
                        format!("the session logs could not be read: {}", error.0),
                    )
                });
        }
        if segments.first().copied() != Some("sessions") {
            return Err(ApiFailure::new(404, code::NOT_FOUND, "no such endpoint"));
        }
        match segments.len() {
            1 => match request.method.as_str() {
                "GET" => self.handle_list(request),
                "POST" => self.handle_create(request),
                _ => Err(method_not_allowed("GET, POST")),
            },
            2 => match request.method.as_str() {
                "GET" => self.handle_detail(segments[1]),
                _ => Err(method_not_allowed("GET")),
            },
            3 => match segments[2] {
                "events" if request.method == "GET" => self.handle_events(request, segments[1]),
                "delete" if request.method == "POST" => self.handle_delete(request, segments[1]),
                "fork" if request.method == "POST" => self.handle_fork(request, segments[1]),
                "messages" if request.method == "POST" => {
                    self.handle_post_message(request, segments[1])
                }
                "cancel" if request.method == "POST" => self.handle_cancel(request, segments[1]),
                "steer" if request.method == "POST" => self.handle_steer(request, segments[1]),
                "workbench" if request.method == "POST" => {
                    self.handle_switch_workbench(request, segments[1])
                }
                "rename" if request.method == "POST" => self.handle_rename(request, segments[1]),
                "archive" if request.method == "POST" => self.handle_archive(request, segments[1]),
                "command" if request.method == "POST" => self.handle_command(request, segments[1]),
                "goal" if request.method == "GET" => self.handle_goal(segments[1]),
                "goal" if request.method == "POST" => self.handle_goal_start(request, segments[1]),
                "todos" if request.method == "GET" => self.handle_todos(segments[1]),
                "activity" if request.method == "GET" => self.handle_activity(request, segments[1]),
                "subagents" if request.method == "GET" => self.handle_subagents(segments[1]),
                "files" if request.method == "GET" => {
                    self.handle_workspace_files(request, segments[1])
                }
                "file" if request.method == "GET" => {
                    self.handle_workspace_file(request, segments[1])
                }
                "file" if request.method == "PUT" => {
                    self.handle_workspace_write(request, segments[1])
                }
                "revert" if request.method == "POST" => {
                    self.handle_workspace_revert(request, segments[1])
                }
                "diff" if request.method == "GET" => {
                    self.handle_workspace_diff(request, segments[1])
                }
                "search" if request.method == "GET" => {
                    self.handle_workspace_search(request, segments[1])
                }
                "stream" => Err(method_not_allowed("GET")),
                "events" => Err(method_not_allowed("GET")),
                "fork" => Err(method_not_allowed("POST")),
                "messages" => Err(method_not_allowed("POST")),
                "cancel" => Err(method_not_allowed("POST")),
                "steer" => Err(method_not_allowed("POST")),
                "workbench" => Err(method_not_allowed("POST")),
                "command" => Err(method_not_allowed("POST")),
                "goal" => Err(method_not_allowed("GET, POST")),
                "todos" => Err(method_not_allowed("GET")),
                "activity" => Err(method_not_allowed("GET")),
                "subagents" => Err(method_not_allowed("GET")),
                "files" => Err(method_not_allowed("GET")),
                "file" => Err(method_not_allowed("GET, PUT")),
                "revert" => Err(method_not_allowed("POST")),
                "diff" => Err(method_not_allowed("GET")),
                "search" => Err(method_not_allowed("GET")),
                _ => Err(ApiFailure::new(404, code::NOT_FOUND, "no such endpoint")),
            },
            4 if segments[2] == "goal" && segments[3] == "end" => {
                if request.method != "POST" {
                    return Err(method_not_allowed("POST"));
                }
                self.handle_goal_end(request, segments[1])
            }
            4 if segments[2] == "approvals" => {
                if request.method != "POST" {
                    return Err(method_not_allowed("POST"));
                }
                self.handle_approval(request, segments[1], segments[3])
            }
            4 if segments[2] == "attachments" => {
                if request.method != "GET" {
                    return Err(method_not_allowed("GET"));
                }
                self.handle_attachment(segments[1], segments[3])
            }
            _ => Err(ApiFailure::new(404, code::NOT_FOUND, "no such endpoint")),
        }
    }

    /// One session's goal, folded from its own log.
    ///
    /// Read-only in the strict sense: `goal_route::read` opens the file for
    /// reading and creates nothing, which matters because
    /// `hearth_session::Store::open` would create the file it cannot find and a
    /// GET must not manufacture a session. A goal that was never set is
    /// `{"goal":null}` -- a fact, not a 404; only a missing log is a 404.
    pub(super) fn handle_goal(&self, id: &str) -> ApiResult<Response> {
        if !valid_session_id(id) {
            return Err(ApiFailure::new(404, code::NOT_FOUND, "no such session"));
        }
        let reply = crate::goal_route::read(&self.session_path(id)).map_err(goal_failure)?;
        Ok(Response::json(200, &reply))
    }

    /// Record a new goal at the end of a session log.
    ///
    /// The read of "is there already an active goal?" and the append run under
    /// one session lock. Without that, two concurrent starts could both see no
    /// goal and write two `goal/created` lines; the fold would keep the last
    /// one, but the first would still be in the log as a goal nobody chose.
    ///
    /// The response is the fold after the append, not a view built from the
    /// request. That is the same rule the read route follows: the log is the
    /// only thing that says what happened.
    pub(super) fn handle_goal_start(&self, request: &Request, id: &str) -> ApiResult<Response> {
        self.prepare_post(request)?;
        if !valid_session_id(id) {
            return Err(ApiFailure::new(404, code::NOT_FOUND, "no such session"));
        }
        let body: crate::goal_route::StartRequest = self
            .parse_json(request)?
            .ok_or_else(|| ApiFailure::new(422, code::UNPROCESSABLE, "a goal needs a text"))?;
        let text = body.text.trim();
        if text.is_empty() {
            return Err(ApiFailure::new(
                422,
                code::UNPROCESSABLE,
                "a goal needs a text: say what to keep working on",
            ));
        }
        if text.len() > MAX_TEXT {
            return Err(ApiFailure::bad(format!(
                "goal text exceeds {MAX_TEXT} bytes"
            )));
        }
        let max_rounds = body.max_rounds.unwrap_or(hearth_goal::DEFAULT_MAX_ROUNDS);
        if max_rounds == 0 {
            return Err(ApiFailure::new(
                422,
                code::UNPROCESSABLE,
                "maxRounds must be at least 1, or the goal can never run",
            ));
        }

        let _slot = self.session_lock(id);
        let _guard = lock_slot(&_slot);
        let log = self.session_path(id);
        let current = crate::goal_route::read_folded(&log).map_err(goal_failure)?;
        if current
            .as_ref()
            .is_some_and(|goal| goal.status == Status::Active)
        {
            return Err(ApiFailure::new(
                409,
                code::CONFLICT,
                "this session already pursues an active goal",
            ));
        }
        let goal_id = hearth_core::new_id().map_err(|error| {
            ApiFailure::new(
                500,
                code::INTERNAL,
                format!("could not allocate a goal id: {error}"),
            )
        })?;
        let goal = Goal::new(goal_id, text, max_rounds);
        hearth_goal::validate(&goal).map_err(|error| {
            ApiFailure::new(422, code::UNPROCESSABLE, error.message().to_string())
        })?;
        let event = hearth_goal::goal_created(id, &goal);
        self.append_locked(id, &event).map_err(|error| {
            ApiFailure::new(
                500,
                code::INTERNAL,
                format!("could not append the goal: {error}"),
            )
        })?;
        drop(_guard);
        drop(_slot);

        let reply = crate::goal_route::read(&log).map_err(goal_failure)?;
        Ok(Response::json(201, &reply))
    }

    /// Record that the active goal is over. Only the operator's three reasons
    /// are accepted here; `exhausted` belongs to the turn loop's budget check.
    pub(super) fn handle_goal_end(&self, request: &Request, id: &str) -> ApiResult<Response> {
        self.prepare_post(request)?;
        if !valid_session_id(id) {
            return Err(ApiFailure::new(404, code::NOT_FOUND, "no such session"));
        }
        let body: crate::goal_route::EndRequest = self.parse_json(request)?.ok_or_else(|| {
            ApiFailure::new(422, code::UNPROCESSABLE, "a goal end needs a reason")
        })?;
        let reason = match body.reason.trim() {
            "complete" => StopReason::Complete,
            "blocked" => StopReason::Blocked,
            "cancelled" => StopReason::Cancelled,
            other => {
                return Err(ApiFailure::new(
                    422,
                    code::UNPROCESSABLE,
                    format!("reason {other:?} is not one of complete, blocked or cancelled"),
                ))
            }
        };
        let note = body
            .note
            .as_deref()
            .map(str::trim)
            .filter(|note| !note.is_empty());
        if note.map(str::len).unwrap_or(0) > MAX_NOTE {
            return Err(ApiFailure::bad(format!("note exceeds {MAX_NOTE} bytes")));
        }

        let _slot = self.session_lock(id);
        let _guard = lock_slot(&_slot);
        let log = self.session_path(id);
        let current = crate::goal_route::read_folded(&log).map_err(goal_failure)?;
        let Some(goal) = current.filter(|goal| goal.status == Status::Active) else {
            return Err(ApiFailure::new(
                409,
                code::CONFLICT,
                "this session has no active goal to end",
            ));
        };
        let event = hearth_goal::goal_ended(id, &goal, reason, note);
        self.append_locked(id, &event).map_err(|error| {
            ApiFailure::new(
                500,
                code::INTERNAL,
                format!("could not append the goal end: {error}"),
            )
        })?;
        drop(_guard);
        drop(_slot);

        let reply = crate::goal_route::read(&log).map_err(goal_failure)?;
        Ok(Response::json(200, &reply))
    }

    /// One session's current plan, folded from the `todo_write` calls in its log.
    ///
    /// This is a read and nothing else, so it answers on a session that has never
    /// run a turn. A session that never called `todo_write` is
    /// `{"todos":[],"updatedAtSeq":0}` -- a fact, not a 404; only a missing
    /// log is a 404, and an unreadable one is never an empty list.
    pub(super) fn handle_todos(&self, id: &str) -> ApiResult<Response> {
        if !valid_session_id(id) {
            return Err(ApiFailure::new(404, code::NOT_FOUND, "no such session"));
        }
        let plan =
            crate::activity_route::read_plan(&self.session_path(id)).map_err(activity_failure)?;
        Ok(Response::json(200, &plan))
    }

    /// Every tool call in this session's log with the outcome the log records.
    ///
    /// A `tool/call` with no matching `tool/result` is
    /// `running`: the log has no conclusion, which covers both a call
    /// still executing and a process that died in the middle of one. Reporting
    /// either as a success would be a claim the log does not make.
    pub(super) fn handle_activity(&self, request: &Request, id: &str) -> ApiResult<Response> {
        // 上限与默认值都在这里：?limit= 说的是「要多少条」，不是「从哪条开始」，
        // 所以非正数直接拒绝，而不是悄悄当成默认值。
        let limit = parse_positive(
            request.query("limit"),
            100,
            500,
            "limit must be a positive integer",
        )?;
        if !valid_session_id(id) {
            return Err(ApiFailure::new(404, code::NOT_FOUND, "no such session"));
        }
        let activity = crate::activity_route::read_activity(&self.session_path(id), limit)
            .map_err(activity_failure)?;
        Ok(Response::json(200, &activity))
    }

    /// The workspace a session was started in, or the failure that says why it
    /// could not be read.
    ///
    /// The workspace is taken from the session's own `session/start` record and
    /// never from the process or the request: the UI should see exactly the tree
    /// the agent was given, no wider and no narrower.
    pub(super) fn session_workspace(&self, id: &str) -> ApiResult<String> {
        if !valid_session_id(id) {
            return Err(ApiFailure::new(404, code::NOT_FOUND, "no such session"));
        }
        let workspace = crate::workspace_route::workspace_of(&self.session_path(id))
            .map_err(workspace_failure)?;
        Ok(workspace)
    }

    /// One directory of the session's workspace.
    ///
    /// Read-only and process-free: it names the tree the agent is working in so
    /// the editor pane can show it. Nothing here can write, so the policy, the
    /// approval prompt and the `tool/call` record still cover every change.
    pub(super) fn handle_workspace_files(
        &self,
        request: &Request,
        id: &str,
    ) -> ApiResult<Response> {
        let workspace = self.session_workspace(id)?;
        let path = request.query("path").unwrap_or("");
        let listing = match &self.shared.options.workspace_backend {
            Some(backend) => backend.list(&workspace, path),
            None => crate::workspace_route::list_dir(&workspace, path),
        }
        .map_err(workspace_failure)?;
        Ok(Response::json(200, &listing.to_json()))
    }

    /// One file of the session's workspace, as text.
    ///
    /// A binary file is answered as `{"binary":true,"text":""}` rather than as an
    /// error: the file exists and the reader is entitled to be told that, instead
    /// of being told the path was wrong.
    pub(super) fn handle_workspace_file(&self, request: &Request, id: &str) -> ApiResult<Response> {
        let workspace = self.session_workspace(id)?;
        let Some(path) = request.query("path") else {
            return Err(ApiFailure::new(
                400,
                code::BAD_REQUEST,
                "the path parameter is required",
            ));
        };
        if path.trim().is_empty() {
            return Err(ApiFailure::new(
                400,
                code::BAD_REQUEST,
                "the path parameter is required",
            ));
        }
        let body = match &self.shared.options.workspace_backend {
            Some(backend) => backend.read(&workspace, path),
            None => crate::workspace_route::read_file(&workspace, path),
        }
        .map_err(workspace_failure)?;
        Ok(Response::json(200, &body.to_json()))
    }

    /// Save an edited buffer back into the session's workspace.
    ///
    /// A person saving a file is not the model calling a tool, so this is not a
    /// `tool/call`: the policy and the approval prompt constrain what the model
    /// may do unwatched, and the person at the keyboard is who they protect. What
    /// a save does need is to be reviewable, which is what the `file/write` event
    /// buys — a record of which bytes replaced which digest, so a later
    /// disagreement between "what the agent read" and "what is on disk" has an
    /// explanation instead of only a suspicion.
    ///
    /// A refused save appends nothing. The write happens first and the event
    /// second, because a line describing bytes that never landed is worse than a
    /// file whose save failed loudly.
    pub(super) fn handle_workspace_write(
        &self,
        request: &Request,
        id: &str,
    ) -> ApiResult<Response> {
        if !self.shared.options.workspace_write {
            return Err(ApiFailure::new(
                403,
                code::FORBIDDEN,
                "this server was started without permission to edit the workspace",
            ));
        }
        self.prepare_post(request)?;
        let workspace = self.session_workspace(id)?;
        let Some(body) = self.parse_json::<FileWriteRequest>(request)? else {
            return Err(ApiFailure::new(
                400,
                code::BAD_REQUEST,
                "a body with path and text is required",
            ));
        };
        if body.path.trim().is_empty() {
            return Err(ApiFailure::new(
                400,
                code::BAD_REQUEST,
                "the path is required",
            ));
        }
        let written = match &self.shared.options.workspace_backend {
            Some(backend) => backend.write(
                &workspace,
                &body.path,
                &body.text,
                body.expected_sha256.as_deref(),
            ),
            None => crate::workspace_route::write_file(
                &workspace,
                &body.path,
                &body.text,
                body.expected_sha256.as_deref(),
            ),
        }
        .map_err(workspace_failure)?;

        let _slot = self.session_lock(id);
        let _guard = lock_slot(&_slot);
        let state = self.fold_session(id).map_err(fold_failure)?;
        let mut event = Event::new(
            id,
            EventType::FILE_WRITE,
            Some(json!({
                "path": written.path,
                "bytes": written.bytes,
                "sha256": written.sha256,
            })),
        );
        // The turn in flight, or nothing when the session is idle: a save is not
        // part of a turn and saying it was one would be a claim about ordering
        // the log cannot support.
        event.turn = state.running;
        self.append_locked(id, &event).map_err(|error| {
            ApiFailure::new(
                500,
                code::INTERNAL,
                format!("the file was saved but its record could not be appended: {error}"),
            )
        })?;
        Ok(Response::json(200, &written.to_json()))
    }

    /// Put one file back to its committed bytes.
    ///
    /// It obeys the same permission as a save (`Options.workspace_write`): a
    /// session whose tools may not touch the workspace must not have its editor
    /// rewrite it either, or the two faces of one session would describe
    /// different trees and the quiet one would win.
    ///
    /// The event is `file/revert`, not `file/write`: both move bytes, but a reader
    /// asking "did a person type this, or did they throw their edit away" needs an
    /// answer the log can give.
    pub(super) fn handle_workspace_revert(
        &self,
        request: &Request,
        id: &str,
    ) -> ApiResult<Response> {
        if !self.shared.options.workspace_write {
            return Err(ApiFailure::new(
                403,
                code::FORBIDDEN,
                "this server was started without permission to edit the workspace",
            ));
        }
        self.prepare_post(request)?;
        let workspace = self.session_workspace(id)?;
        let Some(body) = self.parse_json::<FileRevertRequest>(request)? else {
            return Err(ApiFailure::new(
                400,
                code::BAD_REQUEST,
                "a body with a path is required",
            ));
        };
        if body.path.trim().is_empty() {
            return Err(ApiFailure::new(
                400,
                code::BAD_REQUEST,
                "the path is required",
            ));
        }
        let written = match &self.shared.options.workspace_backend {
            Some(backend) => backend.revert(&workspace, &body.path),
            None => crate::workspace_route::revert_file(&workspace, &body.path),
        }
        .map_err(workspace_failure)?;

        let _slot = self.session_lock(id);
        let _guard = lock_slot(&_slot);
        let state = self.fold_session(id).map_err(fold_failure)?;
        let mut event = Event::new(
            id,
            EventType::FILE_REVERT,
            Some(json!({
                "path": written.path,
                "bytes": written.bytes,
                "sha256": written.sha256,
            })),
        );
        event.turn = state.running;
        self.append_locked(id, &event).map_err(|error| {
            ApiFailure::new(
                500,
                code::INTERNAL,
                format!("the file was restored but its record could not be appended: {error}"),
            )
        })?;
        Ok(Response::json(200, &written.to_json()))
    }
    ///
    /// A workspace that is not a repository, or a machine with no `git`, answers
    /// with an empty list: "nothing is versioned here" is a fact about the tree,
    /// not a failure of the request.
    ///
    /// With `?path=`, the same route answers one file's unified diff instead of
    /// the list. One route rather than two because the question is the same --
    /// "what changed" -- and the answer is the same shape with more detail; two
    /// routes would let the list and the detail disagree about which files are
    /// changed.
    pub(super) fn handle_workspace_diff(&self, request: &Request, id: &str) -> ApiResult<Response> {
        let workspace = self.session_workspace(id)?;
        match request.query("path") {
            Some(path) if !path.trim().is_empty() => {
                let diff = match &self.shared.options.workspace_backend {
                    Some(backend) => backend.diff(&workspace, path),
                    None => crate::workspace_route::diff_for(&workspace, path),
                }
                .map_err(workspace_failure)?;
                Ok(Response::json(200, &diff.to_json()))
            }
            _ => {
                let changes = match &self.shared.options.workspace_backend {
                    Some(backend) => backend.changes(&workspace),
                    None => crate::workspace_route::list_diff(&workspace),
                }
                .map_err(workspace_failure)?;
                let files: Vec<serde_json::Value> =
                    changes.iter().map(|change| change.to_json()).collect();
                Ok(Response::json(200, &serde_json::json!({ "files": files })))
            }
        }
    }

    /// Text search across every file in that workspace.
    ///
    /// Bounded on purpose: the query may be one character, and a workspace may
    /// contain a directory with fifty thousand files in it. The answer says how
    /// many files were read and whether the caps were reached, so "no matches"
    /// and "not looked at" do not wear the same sentence.
    pub(super) fn handle_workspace_search(
        &self,
        request: &Request,
        id: &str,
    ) -> ApiResult<Response> {
        let workspace = self.session_workspace(id)?;
        let query = request.query("q").unwrap_or_default();
        if query.trim().is_empty() {
            return Err(workspace_failure(
                crate::workspace_route::Problem::EmptyQuery,
            ));
        }
        let limit = request
            .query("limit")
            .and_then(|value| value.trim().parse::<usize>().ok())
            .unwrap_or(crate::workspace_route::MAX_MATCHES);
        let found = match &self.shared.options.workspace_backend {
            Some(backend) => backend.search(&workspace, query, limit),
            None => crate::workspace_route::search(&workspace, query, limit),
        }
        .map_err(workspace_failure)?;
        Ok(Response::json(200, &found.to_json()))
    }

    /// The subagent tree of one session, joined with each child's timing.
    ///
    /// A read: it starts no process and appends nothing. A session that has run
    /// but delegated nothing answers with an empty tree, because "no children"
    /// is a fact about a session that exists; only a session with no log at all
    /// is a 404.
    pub(super) fn handle_subagents(&self, id: &str) -> ApiResult<Response> {
        if !valid_session_id(id) {
            return Err(ApiFailure::new(404, code::NOT_FOUND, "no such session"));
        }
        let reply =
            crate::subagent_route::read(&self.shared.options.data_dir, id).map_err(|problem| {
                match problem {
                    crate::subagent_route::Problem::NotFound => {
                        ApiFailure::new(404, code::NOT_FOUND, "no such session")
                    }
                    // The log is there but the walk could not read it. Reporting
                    // that as "no such session" would blame the caller for the disk.
                    crate::subagent_route::Problem::Read(message) => ApiFailure::new(
                        500,
                        code::LOG_READ_FAILED,
                        format!("the subagent tree could not be read: {message}"),
                    ),
                }
            })?;
        Ok(Response::json(200, &reply))
    }

    /// Every board under `<dataDir>/teams/`. A data dir without that directory
    /// answers `{"boards":[]}` and is left without one: creating it here would
    /// make a read look like a run.
    pub(super) fn team_boards(&self) -> ApiResult<teams::Boards> {
        teams::list(&self.shared.options.data_dir)
            .map_err(|error| ApiFailure::new(500, code::LOG_READ_FAILED, error.0))
    }

    pub(super) fn handle_team_board(&self, name: &str) -> ApiResult<Response> {
        // The name is a single path segment or it is nothing. `teams::one`
        // refuses `..`, `.` and every separator before it builds a path, the
        // same order `Blobs::get` checks an attachment id in.
        let board = teams::one(&self.shared.options.data_dir, name)
            .map_err(|error| ApiFailure::new(500, code::LOG_READ_FAILED, error.0))?;
        match board {
            Some(board) => Ok(Response::json(200, &board)),
            // One answer for "unknown" and "not a plain name": the difference
            // would describe the layout of somebody else's disk.
            None => Err(ApiFailure::new(404, code::NOT_FOUND, "no such team board")),
        }
    }

    pub(super) fn handle_attachment(&self, id: &str, name: &str) -> ApiResult<Response> {
        let path = self.session_path(id);
        if !path.is_file() {
            return Err(ApiFailure::new(404, code::NOT_FOUND, "no such session"));
        }
        // The name must appear in *this* session's log. Serving any blob that
        // exists would make every session's URL a key to every other session's
        // files, which is not a property anyone asked for. The log is folded
        // one record at a time; the whole file is never held as a string.
        let mut media_type = None;
        let mut found = false;
        visit_values(&path, |value| {
            if found {
                return Ok(());
            }
            let Some(refs) = value
                .get("payload")
                .and_then(|payload| payload.get("attachments"))
                .and_then(Value::as_array)
            else {
                return Ok(());
            };
            for reference in refs {
                if reference.get("id").and_then(Value::as_str) == Some(name) {
                    found = true;
                    media_type = reference
                        .get("mediaType")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    break;
                }
            }
            Ok(())
        })
        .map_err(|_| {
            ApiFailure::new(
                500,
                code::LOG_READ_FAILED,
                "the session log could not be read",
            )
        })?;
        if !found {
            // One answer for "not in this session" and "never existed": the
            // difference describes somebody else's data.
            return Err(ApiFailure::new(404, code::NOT_FOUND, "no such attachment"));
        }
        let blobs = Blobs::new(self.blob_dir());
        let bytes = blobs
            .get(name)
            .map_err(|_| ApiFailure::new(404, code::NOT_FOUND, "no such attachment"))?;
        let response = Response::new(200, bytes)
            .header(
                "Content-Type",
                media_type
                    .unwrap_or_else(|| "application/octet-stream".to_string())
                    .as_str(),
            )
            // These bytes were uploaded by the operator's own client; running
            // them as a document in the origin that holds the token would be a
            // hole.
            .header("X-Content-Type-Options", "nosniff")
            .header("Content-Disposition", "attachment")
            .header("Cache-Control", "private, max-age=31536000, immutable");
        Ok(response)
    }

    pub(super) fn handle_list(&self, request: &Request) -> ApiResult<Response> {
        let limit = parse_positive(
            request.query("limit"),
            50,
            200,
            "limit must be a positive integer",
        )?;
        let status_filter = request.query("status").unwrap_or("").trim();
        if !status_filter.is_empty()
            && !matches!(
                status_filter,
                status::IDLE
                    | status::RUNNING
                    | status::AWAITING_APPROVAL
                    | status::ENDED
                    | status::ABORTED
            )
        {
            return Err(ApiFailure::bad("unknown status filter")
                .with_details(json!({ "status": status_filter })));
        }
        let cursor = match request.query("cursor") {
            Some(raw) if !raw.is_empty() => {
                Some(decode_cursor(raw).ok_or_else(|| ApiFailure::bad("invalid cursor"))?)
            }
            _ => None,
        };

        let mut states = self.list_sessions().map_err(fold_failure)?;
        states.retain(|state| {
            if !status_filter.is_empty() && state.status() != status_filter {
                return false;
            }
            match &cursor {
                None => true,
                Some((updated, id)) => {
                    state.updated_at < *updated
                        || (state.updated_at == *updated && state.id.as_str() > id.as_str())
                }
            }
        });
        let has_more = states.len() > limit;
        states.truncate(limit);
        let summaries: Vec<SessionSummary> = states.iter().map(SessionState::summary).collect();
        let next_cursor = if has_more {
            states
                .last()
                .map(|state| encode_cursor(state.updated_at, &state.id))
        } else {
            None
        };
        Ok(Response::json(
            200,
            &SessionList {
                sessions: summaries,
                next_cursor,
            },
        ))
    }

    pub(super) fn handle_detail(&self, id: &str) -> ApiResult<Response> {
        let state = self.fold_session(id).map_err(fold_failure)?;
        Ok(Response::json(200, &state.detail()))
    }

    pub(super) fn handle_events(&self, request: &Request, id: &str) -> ApiResult<Response> {
        let state = self.fold_session(id).map_err(fold_failure)?;
        let after = match request.query("after") {
            None => 0,
            Some(value) => value
                .parse::<u64>()
                .map_err(|_| ApiFailure::bad("after must be a non-negative integer"))?,
        };
        let before = match request.query("before") {
            None => None,
            Some(value) => Some(
                value
                    .parse::<u64>()
                    .map_err(|_| ApiFailure::bad("before must be a non-negative integer"))?,
            ),
        };
        if before.is_some() && after > 0 {
            return Err(ApiFailure::bad("after and before cannot be combined"));
        }
        let limit = parse_positive(
            request.query("limit"),
            100,
            1000,
            "limit must be a positive integer",
        )?;
        let mut page = EventsPage {
            session_id: id.to_string(),
            from: 0,
            to: 0,
            last_seq: state.last_seq,
            events: Vec::new(),
            next_after: after,
        };
        if let Some(before) = before {
            // 向前读：取 before 之前最后 limit 条，按 seq 升序，让客户端能
            // prepend 到已有事件前面。`from > 1` 就是还有更早一页的判据。
            let records = read_raw_events_before(&state.path, before, limit)
                .map_err(|_| fold_failure(FoldError::Read))?;
            if records.is_empty() {
                page.next_after = state.last_seq;
                return Ok(Response::json(200, &page));
            }
            page.from = records.first().map(|record| record.0).unwrap_or(0);
            page.to = records.last().map(|record| record.0).unwrap_or(0);
            page.next_after = page.to;
            page.events = records.into_iter().map(|(_, value)| value).collect();
            return Ok(Response::json(200, &page));
        }
        if after >= state.last_seq {
            return Ok(Response::json(200, &page));
        }
        let records = read_raw_events(&state.path, after, limit)
            .map_err(|_| fold_failure(FoldError::Read))?;
        if records.is_empty() {
            page.next_after = state.last_seq;
            return Ok(Response::json(200, &page));
        }
        page.from = records.first().map(|record| record.0).unwrap_or(0);
        page.to = records.last().map(|record| record.0).unwrap_or(0);
        page.next_after = page.to;
        page.events = records.into_iter().map(|(_, value)| value).collect();
        Ok(Response::json(200, &page))
    }
}
