//! `self evolve`: apply an accepted brief to a fresh worktree, one round at a time.

use super::*;

pub(super) fn evolve(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        let _ = stdout.write_all(EVOLVE_USAGE.as_bytes());
        return EXIT_OK;
    }
    let options = match parse_evolve(args, stderr) {
        Ok(options) => options,
        Err(code) => return code,
    };
    let model = if options.model.trim().is_empty() {
        configured_model().unwrap_or_default()
    } else {
        options.model.trim().to_string()
    };
    let run_root = options.out.clone().unwrap_or_else(|| {
        std::env::temp_dir()
            .join("agent-evolution-evolve")
            .join(run_id())
    });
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
    let baseline = match &options.baseline {
        Some(path) => {
            if path.is_absolute() {
                path.clone()
            } else {
                std::env::current_dir()
                    .map(|cwd| cwd.join(path))
                    .unwrap_or_else(|_| path.clone())
            }
        }
        None => match default_baseline_path(&repo) {
            Ok(path) => path,
            Err(message) => {
                let _ = writeln!(stderr, "agent-evolution self: baseline: {message}");
                return EXIT_FAILURE;
            }
        },
    };
    let commit = git_text(&repo, &["rev-parse", "HEAD"]).unwrap_or_default();
    let repo_key = repo.display().to_string();
    let baseline_key = baseline.display().to_string();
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

    if options.dry_run {
        let report = EvolveReport {
            ok: true,
            dry_run: true,
            baseline: baseline_key.clone(),
            baseline_recorded: false,
            baseline_log: None,
            model,
            max_rounds: options.rounds,
            result: "dry-run".to_string(),
            applied: false,
            run_root: run_root.display().to_string(),
            ledger: ledger.as_ref().map(|path| path.display().to_string()),
            best_before: None,
            generation: None,
            tag: None,
            rounds: Vec::new(),
        };
        return render_evolve(options.json, &report, stdout, stderr);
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
    let target = repair_eval_target(&repo);
    let mut baseline_recorded = false;
    let mut baseline_log = None;
    if !baseline.is_file() {
        if let Some(parent) = baseline.parent() {
            if let Err(err) = fs::create_dir_all(parent) {
                let _ = writeln!(
                    stderr,
                    "agent-evolution self: cannot create {}: {err}",
                    parent.display()
                );
                return EXIT_FAILURE;
            }
        }
        let baseline_root = run_root.join("baseline");
        if let Err(err) = fs::create_dir_all(&baseline_root) {
            let _ = writeln!(
                stderr,
                "agent-evolution self: cannot create {}: {err}",
                baseline_root.display()
            );
            return EXIT_FAILURE;
        }
        let run = run_baseline_eval(&repo, &baseline_root, &baseline, &model, &target);
        baseline_log = Some(run.log.clone());
        if !baseline.is_file() {
            let report = EvolveReport {
                ok: false,
                dry_run: false,
                baseline: baseline_key.clone(),
                baseline_recorded: false,
                baseline_log,
                model: model.clone(),
                max_rounds: options.rounds,
                result: "baseline-failed".to_string(),
                applied: false,
                run_root: run_root.display().to_string(),
                ledger: ledger.as_ref().map(|path| path.display().to_string()),
                best_before: None,
                generation: None,
                tag: None,
                rounds: Vec::new(),
            };
            return render_evolve(options.json, &report, stdout, stderr);
        }
        baseline_recorded = true;
    }
    let mut report = EvolveReport {
        ok: false,
        dry_run: false,
        baseline: baseline_key.clone(),
        baseline_recorded,
        baseline_log,
        model: model.clone(),
        max_rounds: options.rounds,
        result: "rounds-exhausted".to_string(),
        applied: false,
        run_root: run_root.display().to_string(),
        ledger: ledger.as_ref().map(|path| path.display().to_string()),
        best_before: None,
        generation: None,
        tag: None,
        rounds: Vec::new(),
    };

    for round in 1..=options.rounds {
        let round_root = run_root.join(format!("round-{round:02}"));
        if let Err(err) = fs::create_dir_all(&round_root) {
            let _ = writeln!(
                stderr,
                "agent-evolution self: cannot create {}: {err}",
                round_root.display()
            );
            report.result = "eval-error".to_string();
            report.ok = false;
            break;
        }

        let eval = run_full_eval(&repo, &round_root, &baseline, &model, &target);
        let passed = eval.exit == EXIT_OK;
        let (score, failed_task) = eval_summary(&round_root.join("eval.json"));
        let brief = if passed {
            None
        } else {
            latest_brief(&round_root)
        };
        let mut row = EvolveRound {
            round,
            eval_exit: eval.exit,
            eval_passed: passed,
            score: score.clone(),
            failed_task: failed_task.clone(),
            brief: brief.as_ref().map(|path| path.display().to_string()),
            eval_log: Some(eval.log),
            repair_exit: None,
            repair_error: None,
            repair: None,
            post_eval_exit: None,
            post_eval_passed: None,
            post_score: None,
            post_eval_log: None,
            generation: None,
            tag: None,
            result: "running".to_string(),
            commit: None,
            applied: false,
        };

        let mut restore_target: Option<usize> = None;
        if let Some((pre_passed, total)) = parse_score(&score) {
            if let Some(best) =
                best_applied_score(&ledger_entries, &repo_key, &baseline_key, &model, total)
            {
                report.best_before = Some(format!("{best}/{total}"));
                if pre_passed < best {
                    if !options.restore {
                        report.result = "ledger-regressed".to_string();
                        report.ok = false;
                        row.result = "ledger-regressed".to_string();
                        report.rounds.push(row);
                        break;
                    }
                    restore_target = Some(best);
                }
            }
        }

        if passed {
            report.result = if report.applied { "evolved" } else { "passed" }.to_string();
            report.ok = true;
            row.result = "passed".to_string();
            report.rounds.push(row);
            break;
        }
        if eval.exit == EXIT_USAGE {
            report.result = "eval-error".to_string();
            report.ok = false;
            row.result = "eval-error".to_string();
            report.rounds.push(row);
            break;
        }
        let Some(failed_task) = failed_task else {
            report.result = "eval-failed".to_string();
            report.ok = false;
            row.result = "eval-failed".to_string();
            report.rounds.push(row);
            break;
        };
        let Some(brief) = brief else {
            report.result = "eval-failed".to_string();
            report.ok = false;
            row.result = "eval-failed".to_string();
            report.rounds.push(row);
            break;
        };

        let repair_args = cycle_repair_args(
            &brief,
            &failed_task,
            &model,
            options.verify.as_deref(),
            options.no_verify,
            false,
        );
        let mut repair_out = Vec::new();
        let mut repair_err = Vec::new();
        let repair_exit = repair(&repair_args, &mut repair_out, &mut repair_err);
        let repair_json: Option<Value> = serde_json::from_slice(&repair_out).ok();
        let repair_ok = repair_exit == EXIT_OK
            && repair_json
                .as_ref()
                .and_then(|value| value.get("ok"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
        row.repair_exit = Some(repair_exit);
        row.repair = repair_json.clone();
        if !repair_ok {
            let text = String::from_utf8_lossy(&repair_err);
            let text = text.trim();
            if !text.is_empty() {
                row.repair_error = Some(tail_chars(text, 600));
            }
        }
        if !repair_ok {
            report.result = "repair-failed".to_string();
            report.ok = false;
            row.result = "repair-failed".to_string();
            report.rounds.push(row);
            break;
        }

        let Some(repair) = repair_json.as_ref() else {
            report.result = "repair-failed".to_string();
            report.ok = false;
            row.result = "repair-failed".to_string();
            report.rounds.push(row);
            break;
        };
        let Some(worktree) = repair.get("worktree").and_then(Value::as_str) else {
            report.result = "repair-failed".to_string();
            report.ok = false;
            row.result = "repair-failed".to_string();
            report.rounds.push(row);
            break;
        };
        let Some(branch) = repair.get("branch").and_then(Value::as_str) else {
            report.result = "repair-failed".to_string();
            report.ok = false;
            row.result = "repair-failed".to_string();
            report.rounds.push(row);
            break;
        };
        let Some(base) = repair.get("base").and_then(Value::as_str) else {
            report.result = "repair-failed".to_string();
            report.ok = false;
            row.result = "repair-failed".to_string();
            report.rounds.push(row);
            break;
        };
        let worktree = PathBuf::from(worktree);
        let post_root = round_root.join("post");
        if let Err(err) = fs::create_dir_all(&post_root) {
            let _ = writeln!(
                stderr,
                "agent-evolution self: cannot create {}: {err}",
                post_root.display()
            );
            report.result = "eval-error".to_string();
            report.ok = false;
            row.result = "eval-error".to_string();
            report.rounds.push(row);
            break;
        }
        let post = run_full_eval(&worktree, &post_root, &baseline, &model, &target);
        let post_score = eval_summary(&post_root.join("eval.json")).0;
        row.post_eval_exit = Some(post.exit);
        row.post_eval_passed = Some(post.exit == EXIT_OK);
        row.post_score = Some(post_score.clone());
        row.post_eval_log = Some(post.log);
        if post.exit != EXIT_OK {
            report.result = "regressed".to_string();
            report.ok = false;
            row.result = "regressed".to_string();
            report.rounds.push(row);
            break;
        }
        let stronger = strictly_stronger(&score, &post_score);
        let restore_gain = restore_target.map(|best| restore_reaches(&score, &post_score, best));
        if !stronger {
            report.result = "not-stronger".to_string();
            report.ok = false;
            row.result = "not-stronger".to_string();
            report.rounds.push(row);
            break;
        }
        if restore_target.is_some() && restore_gain != Some(true) {
            report.result = "not-stronger".to_string();
            report.ok = false;
            row.result = "not-stronger".to_string();
            report.rounds.push(row);
            break;
        }
        if restore_target.is_none() {
            if let Some((best_passed, best_total)) =
                report.best_before.as_deref().and_then(parse_score)
            {
                if let Some((post_passed, total)) = parse_score(&post_score) {
                    if total == best_total && post_passed <= best_passed {
                        report.result = "not-stronger".to_string();
                        report.ok = false;
                        row.result = "not-stronger".to_string();
                        report.rounds.push(row);
                        break;
                    }
                }
            }
        }

        if options.apply {
            match apply_repair(&repo, &worktree, branch, base) {
                Ok(()) => {
                    row.applied = true;
                    report.applied = true;
                    let generation = next_generation(&ledger_entries, &repo_key)
                        + report.rounds.iter().filter(|round| round.applied).count();
                    row.generation = Some(generation);
                    report.generation = Some(generation);
                    if options.tag {
                        match create_generation_tag(&repo, generation) {
                            Ok(tag) => {
                                row.tag = Some(tag.clone());
                                report.tag = Some(tag);
                            }
                            Err(message) => {
                                report.result = "tag-failed".to_string();
                                report.ok = false;
                                row.result = "tag-failed".to_string();
                                row.commit = git_text(&repo, &["rev-parse", "HEAD"]).ok();
                                let _ = writeln!(stderr, "agent-evolution self: tag: {message}");
                                report.rounds.push(row);
                                break;
                            }
                        }
                    }
                    let restored = restore_target
                        .map(|best| {
                            parse_score(&post_score)
                                .map(|(passed, _)| passed == best)
                                .unwrap_or(false)
                        })
                        .unwrap_or(false);
                    report.result = if restored { "restored" } else { "evolved" }.to_string();
                    report.ok = true;
                    row.result = if restored { "restored" } else { "evolved" }.to_string();
                    row.commit = git_text(&repo, &["rev-parse", "HEAD"]).ok();
                    report.rounds.push(row);
                }
                Err(message) => {
                    report.result = "apply-failed".to_string();
                    report.ok = false;
                    row.result = "apply-failed".to_string();
                    let _ = writeln!(stderr, "agent-evolution self: apply: {message}");
                    report.rounds.push(row);
                }
            }
            if !report.ok {
                break;
            }
        } else {
            report.result = "proposal".to_string();
            report.ok = true;
            row.result = "proposal".to_string();
            report.rounds.push(row);
            break;
        }
    }

    if let Some(path) = &ledger {
        // One run can merge more than one generation. Record every round that
        // ended in a merge, not only the last one, so `history` and the score
        // floor see each generation. A trailing green round after an apply is
        // the run's stopping condition, not another generation, so it is
        // omitted when an earlier round already applied.
        for entry in ledger_entries_for_rounds(
            &report.rounds,
            &repo_key,
            &baseline_key,
            &model,
            &commit,
            &report.run_root,
        ) {
            if let Err(message) = append_ledger(path, &entry) {
                let _ = writeln!(stderr, "agent-evolution self: ledger: {message}");
                report.ok = false;
                report.result = "ledger-failed".to_string();
                break;
            }
        }
    }

    render_evolve(options.json, &report, stdout, stderr)
}

fn render_evolve(
    json: bool,
    report: &EvolveReport,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32 {
    if json {
        match serde_json::to_string_pretty(report) {
            Ok(text) => {
                let _ = writeln!(stdout, "{text}");
            }
            Err(err) => {
                let _ = writeln!(stderr, "agent-evolution self: json: {err}");
                return EXIT_FAILURE;
            }
        }
    } else {
        let _ = writeln!(
            stdout,
            "self evolve: {}",
            if report.ok { "ok" } else { "FAILED" }
        );
        let _ = writeln!(stdout, "  baseline: {}", report.baseline);
        if report.baseline_recorded {
            let _ = writeln!(stdout, "  recorded: yes");
        }
        if let Some(log) = &report.baseline_log {
            let _ = writeln!(stdout, "  baseline log: {log}");
        }
        let _ = writeln!(
            stdout,
            "  model:    {}",
            if report.model.is_empty() {
                "(configured)"
            } else {
                &report.model
            }
        );
        let _ = writeln!(
            stdout,
            "  rounds:   {} of at most {}",
            report.rounds.len(),
            report.max_rounds
        );
        let _ = writeln!(stdout, "  result:   {}", report.result);
        let _ = writeln!(stdout, "  run:      {}", report.run_root);
        if let Some(ledger) = &report.ledger {
            let _ = writeln!(stdout, "  ledger:   {ledger}");
        }
        if let Some(best) = &report.best_before {
            let _ = writeln!(stdout, "  best:     {best}");
        }
        if let Some(generation) = report.generation {
            let _ = writeln!(stdout, "  gen:      {generation}");
        }
        if let Some(tag) = &report.tag {
            let _ = writeln!(stdout, "  tag:      {tag}");
            let _ = writeln!(stdout, "  review:   agent-evolution self review --to {tag}");
        }
        for row in &report.rounds {
            let _ = writeln!(
                stdout,
                "  round {}: eval {} score {}",
                row.round,
                if row.eval_passed { "PASS" } else { "FAIL" },
                row.score
            );
            if let Some(task) = &row.failed_task {
                let _ = writeln!(stdout, "    failed: {task}");
            }
            if let Some(brief) = &row.brief {
                let _ = writeln!(stdout, "    brief:  {brief}");
            }
            if let Some(code) = row.repair_exit {
                let _ = writeln!(stdout, "    repair: exit {code}");
            }
            if let Some(summary) = row
                .repair
                .as_ref()
                .and_then(|repair| repair.get("agentSummary"))
                .and_then(Value::as_str)
            {
                let _ = writeln!(stdout, "    change:");
                for line in summary.lines() {
                    let _ = writeln!(stdout, "      {line}");
                }
            }
            if let Some(error) = &row.repair_error {
                let _ = writeln!(stdout, "    error:  {error}");
            }
            if let Some(post) = &row.post_score {
                let _ = writeln!(
                    stdout,
                    "    post:   eval {} score {}",
                    if row.post_eval_passed.unwrap_or(false) {
                        "PASS"
                    } else {
                        "FAIL"
                    },
                    post
                );
            }
            if row.applied {
                let _ = writeln!(stdout, "    applied: yes");
            }
        }
    }
    if report.ok {
        EXIT_OK
    } else {
        EXIT_FAILURE
    }
}
