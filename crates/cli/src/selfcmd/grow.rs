//! `self grow`: turn a brief into new eval cards, optionally verifying them.

use super::*;

pub(super) fn grow(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        let _ = stdout.write_all(GROW_USAGE.as_bytes());
        return EXIT_OK;
    }
    let options = match parse_grow(args, stderr) {
        Ok(options) => options,
        Err(code) => return code,
    };
    let model = if options.model.trim().is_empty() {
        configured_model().unwrap_or_default()
    } else {
        options.model.trim().to_string()
    };
    let repo = match primary_repo_root() {
        Ok(path) => path,
        Err(message) => {
            let _ = writeln!(stderr, "agent-evolution self: repository: {message}");
            return EXIT_FAILURE;
        }
    };
    if let Err(message) = require_clean(&repo) {
        let _ = writeln!(stderr, "agent-evolution self: {message}");
        return EXIT_FAILURE;
    }
    let base = match git_text(&repo, &["rev-parse", "HEAD"]) {
        Ok(sha) => sha,
        Err(message) => {
            let _ = writeln!(stderr, "agent-evolution self: HEAD: {message}");
            return EXIT_FAILURE;
        }
    };
    let run_id = run_id();
    let run_root = options.out.clone().unwrap_or_else(|| {
        std::env::temp_dir()
            .join("agent-evolution-grow")
            .join(&run_id)
    });
    let worktree = run_root.join("worktree");
    let branch = format!("agent-evolution-grow-{run_id}");
    let session = format!("s_grow_{}", run_id.replace([':', '+'], "-"));
    let ledger = if options.no_ledger {
        None
    } else {
        let path = match &options.ledger {
            Some(path) => path.clone(),
            None => match crate::default_data_dir() {
                Ok(dir) => dir.join("evolve").join("ledger.jsonl"),
                Err(err) => {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: cannot resolve the default ledger: {}; pass --ledger or --no-ledger",
                        err.message()
                    );
                    return EXIT_FAILURE;
                }
            },
        };
        Some(if path.is_absolute() {
            path
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(&path))
                .unwrap_or(path)
        })
    };
    let ledger_entries = match &ledger {
        Some(path) => match read_ledger(path) {
            Ok(entries) => entries,
            Err(message) => {
                let _ = writeln!(stderr, "agent-evolution self: ledger: {message}");
                return EXIT_FAILURE;
            }
        },
        None => Vec::new(),
    };
    let mut report = GrowReport {
        ok: false,
        dry_run: options.dry_run,
        from_card: options.from.clone(),
        new_card: "?".to_string(),
        model: model.clone(),
        repo: repo.display().to_string(),
        worktree: worktree.display().to_string(),
        branch: branch.clone(),
        base: base.clone(),
        session: session.clone(),
        agent_exit: 0,
        agent_reason: "not-run".to_string(),
        steps: 0,
        card_path: None,
        card_commit: None,
        offline: Check::skipped("", "not-run"),
        live: Check::skipped("", "not-run"),
        pre_full: None,
        pre_score: None,
        repair_exit: None,
        repair_error: None,
        repair: None,
        post_full: None,
        post_score: None,
        result: "dry-run".to_string(),
        applied: false,
        generation: None,
        tag: None,
        ledger: ledger.as_ref().map(|path| path.display().to_string()),
        run_root: run_root.display().to_string(),
    };
    if options.dry_run {
        report.ok = true;
        return render_grow(options.json, &report, stdout, stderr);
    }
    if model.trim().is_empty() {
        report.result = "no-model".to_string();
        let _ = writeln!(
            stderr,
            "agent-evolution self: grow needs a model; pass --model"
        );
        return render_grow(options.json, &report, stdout, stderr);
    }
    if let Err(err) = fs::create_dir_all(&run_root) {
        let _ = writeln!(
            stderr,
            "agent-evolution self: cannot create {}: {err}",
            run_root.display()
        );
        return EXIT_FAILURE;
    }
    let run_root = if run_root.is_absolute() {
        run_root
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(&run_root))
            .unwrap_or(run_root)
    };
    report.run_root = run_root.display().to_string();
    if let Err(message) = create_worktree(&repo, &worktree, &branch, &base) {
        let _ = writeln!(stderr, "agent-evolution self: worktree: {message}");
        return EXIT_FAILURE;
    }
    if let Err(message) = exclude_agent_scratch(&worktree) {
        let _ = writeln!(stderr, "agent-evolution self: worktree exclude: {message}");
        return EXIT_FAILURE;
    }
    let (new_id, old_total, card_name) = if let Some(card_file) = &options.card {
        let text = match fs::read_to_string(card_file) {
            Ok(text) => text,
            Err(err) => {
                report.result = "card-error".to_string();
                let _ = writeln!(
                    stderr,
                    "agent-evolution self: read replay card {}: {err}",
                    card_file.display()
                );
                return render_grow(options.json, &report, stdout, stderr);
            }
        };
        let value: Value = match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(err) => {
                report.result = "invalid-card".to_string();
                let _ = writeln!(
                    stderr,
                    "agent-evolution self: replay card is not JSON: {err}"
                );
                return render_grow(options.json, &report, stdout, stderr);
            }
        };
        let Some(id) = value.get("id").and_then(Value::as_str) else {
            report.result = "invalid-card".to_string();
            let _ = writeln!(stderr, "agent-evolution self: replay card has no id");
            return render_grow(options.json, &report, stdout, stderr);
        };
        if id.trim().is_empty() {
            report.result = "invalid-card".to_string();
            let _ = writeln!(stderr, "agent-evolution self: replay card has an empty id");
            return render_grow(options.json, &report, stdout, stderr);
        }
        let (_, old_total) = match next_card_id(&worktree) {
            Ok(value) => value,
            Err(message) => {
                report.result = "card-error".to_string();
                let _ = writeln!(stderr, "agent-evolution self: card id: {message}");
                return render_grow(options.json, &report, stdout, stderr);
            }
        };
        let name = format!("{}-harder.json", id.to_ascii_lowercase());
        let relative = format!("tests/golden/general/{name}");
        let path = worktree.join(&relative);
        if let Some(parent) = path.parent() {
            if let Err(err) = fs::create_dir_all(parent) {
                report.result = "card-error".to_string();
                let _ = writeln!(
                    stderr,
                    "agent-evolution self: create {}: {err}",
                    parent.display()
                );
                return render_grow(options.json, &report, stdout, stderr);
            }
        }
        if let Err(err) = fs::write(&path, &text) {
            report.result = "card-error".to_string();
            let _ = writeln!(
                stderr,
                "agent-evolution self: write {}: {err}",
                path.display()
            );
            return render_grow(options.json, &report, stdout, stderr);
        }
        report.agent_reason = "replay".to_string();
        (id.to_string(), old_total, name)
    } else {
        let (new_id, old_total) = match next_card_id(&worktree) {
            Ok(value) => value,
            Err(message) => {
                report.result = "card-error".to_string();
                let _ = writeln!(stderr, "agent-evolution self: card id: {message}");
                return render_grow(options.json, &report, stdout, stderr);
            }
        };
        let card_name = format!("{}-harder.json", new_id.to_ascii_lowercase());
        let prompt = grow_prompt(&worktree, &options.from, &new_id, &card_name);
        let child = match run_repair_turn(&worktree, &session, &model, &prompt) {
            Ok(report) => report,
            Err(message) => {
                report.result = "author-failed".to_string();
                let _ = writeln!(stderr, "agent-evolution self: grow turn: {message}");
                let _ = writeln!(
                    stderr,
                    "agent-evolution self: worktree kept at {}",
                    worktree.display()
                );
                return render_grow(options.json, &report, stdout, stderr);
            }
        };
        report.agent_exit = child.exit;
        report.agent_reason = child.reason;
        report.steps = child.steps;

        let card_relative = format!("tests/golden/general/{card_name}");
        let status = git_text(&worktree, &["status", "--porcelain"]).unwrap_or_default();
        let only_card = status.lines().all(|line| {
            let line = line.trim();
            line.is_empty()
                || line == format!("?? {card_relative}")
                || line == format!("?? {card_relative}/")
        });
        if !worktree.join(&card_relative).is_file() || !only_card {
            report.result = "scope-violation".to_string();
            let _ = writeln!(
                stderr,
                "agent-evolution self: the author turn did not leave exactly one new card at {card_relative}"
            );
            let _ = writeln!(stderr, "agent-evolution self: status:\n{status}");
            return render_grow(options.json, &report, stdout, stderr);
        }
        (new_id, old_total, card_name)
    };
    report.new_card = new_id.clone();

    let card_relative = format!("tests/golden/general/{card_name}");
    let card_path = worktree.join(&card_relative);
    let card_text = match fs::read_to_string(&card_path) {
        Ok(text) => text,
        Err(err) => {
            report.result = "card-error".to_string();
            let _ = writeln!(stderr, "agent-evolution self: read card: {err}");
            return render_grow(options.json, &report, stdout, stderr);
        }
    };
    let card: Value = match serde_json::from_str(&card_text) {
        Ok(value) => value,
        Err(err) => {
            report.result = "invalid-card".to_string();
            let _ = writeln!(stderr, "agent-evolution self: card is not JSON: {err}");
            return render_grow(options.json, &report, stdout, stderr);
        }
    };
    if card.get("id").and_then(Value::as_str) != Some(new_id.as_str()) {
        report.result = "invalid-card".to_string();
        let _ = writeln!(stderr, "agent-evolution self: card id is not {new_id}");
        return render_grow(options.json, &report, stdout, stderr);
    }
    report.card_path = Some(card_path.display().to_string());

    let target = repair_eval_target(&repo);
    let offline = run_offline_card(&worktree, &target, &new_id, &run_root.join("offline.log"));
    report.offline = offline;
    if !report.offline.passed {
        report.result = "invalid-card".to_string();
        return render_grow(options.json, &report, stdout, stderr);
    }

    let live_root = run_root.join("live");
    if let Err(err) = fs::create_dir_all(&live_root) {
        report.result = "eval-error".to_string();
        let _ = writeln!(
            stderr,
            "agent-evolution self: cannot create {}: {err}",
            live_root.display()
        );
        return render_grow(options.json, &report, stdout, stderr);
    }
    let live = run_eval_card_with_brief(
        &worktree,
        &target,
        &new_id,
        &model,
        &live_root,
        &live_root.join("eval.log"),
    );
    report.live = live;
    if report.live.passed {
        report.ok = true;
        report.result = "already-capable".to_string();
        let _ = writeln!(
            stderr,
            "agent-evolution self: the new card passed unchanged; it is not harder, so it was not merged"
        );
        return render_grow(options.json, &report, stdout, stderr);
    }

    if let Err(message) = git_text(&worktree, &["add", &card_relative]) {
        report.result = "commit-failed".to_string();
        let _ = writeln!(stderr, "agent-evolution self: git add: {message}");
        return render_grow(options.json, &report, stdout, stderr);
    }
    if let Err(message) = git_text(
        &worktree,
        &["commit", "-m", &format!("grow: 新增更难的评测卡 {new_id}")],
    ) {
        report.result = "commit-failed".to_string();
        let _ = writeln!(stderr, "agent-evolution self: git commit: {message}");
        return render_grow(options.json, &report, stdout, stderr);
    }
    report.card_commit = git_text(&worktree, &["rev-parse", "HEAD"]).ok();

    let pre_root = run_root.join("pre");
    if let Err(err) = fs::create_dir_all(&pre_root) {
        report.result = "eval-error".to_string();
        let _ = writeln!(
            stderr,
            "agent-evolution self: cannot create {}: {err}",
            pre_root.display()
        );
        return render_grow(options.json, &report, stdout, stderr);
    }
    let pre = run_all_eval(&worktree, &pre_root, &model, &target);
    let (pre_score, pre_failed) = eval_summary(&pre_root.join("eval.json"));
    report.pre_full = Some(Check {
        command: "agent-evolution eval --general --live (all cards)".to_string(),
        ran: true,
        passed: pre.exit == EXIT_OK,
        exit_code: Some(pre.exit),
        tail: format!("score {pre_score}"),
        log: Some(pre.log),
    });
    report.pre_score = Some(pre_score.clone());
    let expected_pre = format!("{old_total}/{}", old_total + 1);
    if pre_score != expected_pre || pre_failed.as_deref() != Some(new_id.as_str()) {
        report.result = "pre-regressed".to_string();
        let _ = writeln!(
            stderr,
            "agent-evolution self: before repair the old set is not intact: {pre_score} (expected {expected_pre}, first failure {pre_failed:?})"
        );
        return render_grow(options.json, &report, stdout, stderr);
    }

    let Some(brief) = latest_brief(&live_root) else {
        report.result = "eval-failed".to_string();
        let _ = writeln!(stderr, "agent-evolution self: no failure brief was written");
        return render_grow(options.json, &report, stdout, stderr);
    };
    let mut repair_args = vec![
        "repair".to_string(),
        brief.display().to_string(),
        "--task".to_string(),
        new_id.clone(),
        "--json".to_string(),
        "--apply".to_string(),
    ];
    if !model.is_empty() {
        repair_args.push("--model".to_string());
        repair_args.push(model.clone());
    }
    if options.no_verify {
        repair_args.push("--no-verify".to_string());
    } else {
        repair_args.push("--verify".to_string());
        repair_args.push(
            options
                .verify
                .clone()
                .unwrap_or_else(|| "cargo test --offline -p agent-evolution-cli".to_string()),
        );
    }
    match run_self_repair_child(&worktree, &repair_args) {
        Ok((exit, value, err)) => {
            report.repair_exit = Some(exit);
            report.repair = Some(value.clone());
            if exit != EXIT_OK || value.get("ok").and_then(Value::as_bool) != Some(true) {
                report.result = "repair-failed".to_string();
                if !err.trim().is_empty() {
                    report.repair_error = Some(tail_chars(err.trim(), 600));
                }
                return render_grow(options.json, &report, stdout, stderr);
            }
        }
        Err(message) => {
            report.result = "repair-failed".to_string();
            report.repair_error = Some(message);
            return render_grow(options.json, &report, stdout, stderr);
        }
    }

    let post_root = run_root.join("post");
    if let Err(err) = fs::create_dir_all(&post_root) {
        report.result = "eval-error".to_string();
        let _ = writeln!(
            stderr,
            "agent-evolution self: cannot create {}: {err}",
            post_root.display()
        );
        return render_grow(options.json, &report, stdout, stderr);
    }
    let post = run_all_eval(&worktree, &post_root, &model, &target);
    let (post_score, post_failed) = eval_summary(&post_root.join("eval.json"));
    report.post_full = Some(Check {
        command: "agent-evolution eval --general --live (all cards)".to_string(),
        ran: true,
        passed: post.exit == EXIT_OK,
        exit_code: Some(post.exit),
        tail: format!("score {post_score}"),
        log: Some(post.log),
    });
    report.post_score = Some(post_score.clone());
    let expected_post = format!("{}/{}", old_total + 1, old_total + 1);
    if post.exit != EXIT_OK || post_score != expected_post || post_failed.is_some() {
        report.result = "regressed".to_string();
        return render_grow(options.json, &report, stdout, stderr);
    }

    if options.apply {
        if let Err(message) = apply_repair(&repo, &worktree, &branch, &base) {
            report.result = "apply-failed".to_string();
            let _ = writeln!(stderr, "agent-evolution self: apply: {message}");
            return render_grow(options.json, &report, stdout, stderr);
        }
        report.applied = true;
        let generation = next_generation(&ledger_entries, &repo.display().to_string());
        report.generation = Some(generation);
        if options.tag {
            match create_generation_tag(&repo, generation) {
                Ok(tag) => report.tag = Some(tag),
                Err(message) => {
                    report.result = "tag-failed".to_string();
                    let _ = writeln!(stderr, "agent-evolution self: tag: {message}");
                    return render_grow(options.json, &report, stdout, stderr);
                }
            }
        }
        report.result = "grown".to_string();
        report.ok = true;
    } else {
        report.result = "proposal".to_string();
        report.ok = true;
    }

    if let Some(path) = &ledger {
        let commit = if report.applied {
            git_text(&repo, &["rev-parse", "HEAD"]).unwrap_or_else(|_| base.clone())
        } else {
            report.card_commit.clone().unwrap_or_else(|| base.clone())
        };
        let entry = EvolveLedgerEntry {
            recorded_at: agent_evolution_market::store::now_rfc3339(),
            repo: repo.display().to_string(),
            baseline: "grow".to_string(),
            model: model.clone(),
            commit,
            pre_score: pre_score.clone(),
            post_score: Some(post_score.clone()),
            result: report.result.clone(),
            applied: report.applied,
            failed_task: Some(new_id.clone()),
            friction: None,
            generation: report.generation,
            tag: report.tag.clone(),
            run_root: report.run_root.clone(),
        };
        if let Err(message) = append_ledger(path, &entry) {
            let _ = writeln!(stderr, "agent-evolution self: ledger: {message}");
            report.ok = false;
            report.result = "ledger-failed".to_string();
        }
    }
    render_grow(options.json, &report, stdout, stderr)
}

fn render_grow(
    json: bool,
    report: &GrowReport,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32 {
    if json {
        return match serde_json::to_string_pretty(report) {
            Ok(text) => {
                let _ = writeln!(stdout, "{text}");
                if report.ok {
                    EXIT_OK
                } else {
                    EXIT_FAILURE
                }
            }
            Err(err) => {
                let _ = writeln!(stderr, "agent-evolution self: json: {err}");
                EXIT_FAILURE
            }
        };
    }
    let _ = writeln!(
        stdout,
        "self grow: {}",
        if report.ok { "ok" } else { "FAILED" }
    );
    let _ = writeln!(stdout, "  result:   {}", report.result);
    let _ = writeln!(
        stdout,
        "  cards:    {} -> {}",
        report.from_card, report.new_card
    );
    let _ = writeln!(stdout, "  repo:     {}", report.repo);
    let _ = writeln!(stdout, "  worktree: {}", report.worktree);
    let _ = writeln!(stdout, "  run:      {}", report.run_root);
    let _ = writeln!(
        stdout,
        "  author:   exit {} in {} steps: {}",
        report.agent_exit, report.steps, report.agent_reason
    );
    render_check(stdout, "offline", &report.offline);
    render_check(stdout, "live-new", &report.live);
    if let Some(check) = &report.pre_full {
        render_check(stdout, "pre-full", check);
    }
    if let Some(score) = &report.pre_score {
        let _ = writeln!(stdout, "  pre:      {score}");
    }
    if let Some(repair) = &report.repair {
        let _ = writeln!(
            stdout,
            "  repair:   {} (exit {})",
            repair.get("ok").and_then(Value::as_bool).unwrap_or(false),
            report.repair_exit.unwrap_or(-1)
        );
        if let Some(patch) = repair.get("patch").and_then(Value::as_str) {
            let _ = writeln!(stdout, "  patch:    {patch}");
        }
    } else if let Some(error) = &report.repair_error {
        let _ = writeln!(stdout, "  repair:   {error}");
    }
    if let Some(check) = &report.post_full {
        render_check(stdout, "post-full", check);
    }
    if let Some(score) = &report.post_score {
        let _ = writeln!(stdout, "  post:     {score}");
    }
    if let Some(generation) = report.generation {
        let _ = writeln!(
            stdout,
            "  gen:      {generation}  {}",
            report.tag.as_deref().unwrap_or("-")
        );
    }
    if let Some(ledger) = &report.ledger {
        let _ = writeln!(stdout, "  ledger:   {ledger}");
    }
    if !report.ok {
        let _ = writeln!(
            stderr,
            "agent-evolution self: grow failed: {}",
            report.result
        );
        EXIT_FAILURE
    } else {
        EXIT_OK
    }
}
