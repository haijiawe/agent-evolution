//! `agent-evolution self repair` — turn one eval failure brief into an isolated patch.
//!
//! This command is deliberately the slow half of self-improvement: it does not
//! let the model edit the checkout it was run from. It creates a git worktree,
//! runs exactly one `agent-evolution chat` turn there, records the diff, then asks the
//! repository's own gate whether the patch is real. A failed gate keeps the
//! worktree for inspection; nothing is merged unless the operator passes
//! `--apply` and every requested check passed.
//!
//! The brief is data, not a command. The child gets it as a block after the
//! rules, with the worktree path repeated, because a card's final answer can
//! contain arbitrary text and must not be able to rewrite the repair contract.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{one_line, EXIT_FAILURE, EXIT_OK, EXIT_USAGE};

mod habit;
mod repair;
mod review;
#[cfg(test)]
mod tests;

use repair::*;

pub const USAGE: &str = "usage: agent-evolution self <command> [flags]

`self repair` turns one evaluation failure brief into an isolated patch. It
creates a git worktree from the current HEAD, runs one repair turn there, writes
the diff and logs, then runs the repository's gate and optionally reruns the card.
Nothing is merged unless --apply is passed and every requested check passed.

commands:
  repair <brief-dir>   open a worktree and repair one brief
  cycle --task <id>    run one live card through eval and repair
  evolve [--baseline <file>]
                       run the full live set, repair the first failure, and
                       rerun the full set before merging
  grow --from <card>   author a harder card, prove it fails, repair it, and
                       require the old set plus the new card to pass
  skill --from <card> --name <name>
                       turn a card into a validated, reusable SKILL.md
  habit                review my own session logs and propose features
  habit --evolve       review, select one friction, and repair it in isolation
  history              print the evolution ledger for the current repository
  review               audit what changed between two generations

flags:
  --model <id>         model for the repair turn and the card retest
  --task <id>          card to rerun (repair) or run (cycle), for example G6
  --verify <command>   command to run in the worktree (default: check.ps1 on
                       Windows, make check elsewhere)
  --no-verify          do not run a verification command
  --apply              fast-forward the repair branch into the main checkout
                       (requires at least one check that actually ran)
  --dry-run            validate the brief and print the plan; create nothing
  --json               print one JSON object instead of the human report
  -h, --help           print this message

The brief is untrusted input. The child is confined to the worktree and told
not to edit expected values, task cards, or the main checkout. A repair that
passes the gate is still a proposal until --apply is used.

`self cycle` runs one live card through `eval`, hands the failure brief to
`self repair`, and optionally repeats after a verified repair is applied.

exit: 0 repair and every requested check passed, 1 a check failed, 2 usage error
";

const CYCLE_USAGE: &str = "usage: agent-evolution self cycle --task <id> [flags]

Runs one live card, turns a failure into a brief, repairs it in an isolated
worktree, and (with --apply) can repeat from the merged checkout. The default is
one round and no merge: a verified patch is left as a proposal.

flags:
  --task <id>          card to run (required, for example G6)
  --model <id>         model for eval and repair (default: configured model)
  --rounds <n>         stop after n repair rounds (default: 1, max: 5)
  --verify <command>   gate command inside the repair worktree
                       (default: check.ps1 on Windows, make check elsewhere)
  --no-verify          skip the repository gate; the card retest still runs
  --apply              merge each verified repair before the next round
  --out <dir>          evidence root (default: a new directory under the
                       system temporary directory)
  --dry-run            validate the checkout and print the plan; run no model
  --json               print one JSON object instead of the human report
  -h, --help           print this message

Each round writes eval.json, eval.log, and the generated brief under
<out>/round-NN. Repair worktrees are kept for inspection, including failures.

exit: 0 the card passed or a verified proposal is ready, 1 the cycle failed,
2 usage error
";

const EVOLVE_USAGE: &str = "usage: agent-evolution self evolve [--baseline <file>] [flags]

Runs the full general-live card set against an existing baseline, chooses the
first failed card, repairs it in an isolated worktree, then reruns the full set
on the repaired worktree. Nothing is merged unless the full set passes, the
baseline gate passes, and --apply is given. A proposal is the default.

When --baseline is omitted, the per-repository path under
<data-dir>/evolve/baselines/ is used. If that file does not exist, one full live
run is recorded there first; a failed run is never accepted as a baseline.

flags:
  --baseline <file>    passing general-live report used as the regression gate
                       (default: <data-dir>/evolve/baselines/<repo>-<hash>.json)
  --model <id>         model for eval and repair (default: configured model)
  --rounds <n>         stop after n repair rounds (default: 1, max: 5)
  --verify <command>   gate command inside the repair worktree
                       (default: check.ps1 on Windows, make check elsewhere)
  --no-verify          skip the repository gate; the full card retest still runs
  --apply              merge a repair only after the full set is green
  --restore            when the checkout is below the ledger best, allow a
                       repair that climbs back to it; the result is `restored`
                       and must still end strictly above the pre score
  --no-tag             do not create the local `evolve/gen-NNNN` tag on apply
  --out <dir>          evidence root (default: a new directory under the
                       system temporary directory)
  --ledger <file>      append-only run ledger (default: <data-dir>/evolve/
                       ledger.jsonl); a later run may not merge below the
                       best score already recorded for this repo and baseline
  --no-ledger          do not read or write the run ledger
  --dry-run            validate the checkout and baseline; run no model
  --json               print one JSON object instead of the human report
  -h, --help           print this message

Each round writes eval.json, eval.log, and the generated brief under
<out>/round-NN. A repair worktree is kept for inspection, including failures.
The score is passed/total over the full set; a repair that does not strictly
increase the passed count, or that loses a card that passed before, is rejected.
The ledger is append-only: failed and proposal runs are recorded, but only an
applied run raises the score that later runs must strictly beat. A successful
apply also creates a lightweight local tag `evolve/gen-NNNN`, so
`git diff evolve/gen-0001..evolve/gen-0002` shows what one generation changed;
`agent-evolution self history` lists them.

exit: 0 the full set passed or a verified proposal is ready, 1 the evolution
failed (including a tag that could not be created after a merge), 2 usage error
";

const HABIT_EVOLVE_USAGE: &str = "usage: agent-evolution self habit --evolve [flags]

Runs the habit review over real sessions, chooses the first friction (or the one
named by --friction), writes its brief, and hands that brief to the isolated
repair engine with --from-habit. A repair is a proposal unless --apply is given;
--apply requires a green repository gate and, when --recheck is given, a recheck
that is not worse. Only then does it merge, append one ledger entry, and create
the local tag evolve/gen-NNNN.

habit flags:
  --sessions <dir>     session log directory (default: <data-dir>/sessions)
  --days <n>           review the last n days (default: 14)
  --limit <n>          maximum session files to consider (default: 200)
  --out <dir>          evidence root (default: <data-dir>/habit)
  --friction <id>      select H1…H5 explicitly instead of the first friction

H1 counts long turns in user sessions only. `s_self_*` repair turns are not
user friction, so the repair cannot raise the number it is trying to lower.

evolve flags:
  --model <id>         model for the repair (default: configured model)
  --verify <command>   gate command inside the repair worktree
                       (default: check.ps1 on Windows, make check elsewhere)
  --no-verify          skip the repository gate; --apply is then refused
  --apply              merge only after the gate is green and, with --recheck,
                       the same friction is not worse
  --recheck            run the habit review before merge and record the same
                       friction's raw count as postScore; worse or unreadable
                       means `rejected`, no tag, and the worktree is kept
  --ledger <file>      append-only run ledger (default: <data-dir>/evolve/
                       ledger.jsonl)
  --no-ledger          do not read or write the run ledger
  --no-tag             do not create the local `evolve/gen-NNNN` tag on apply
  --dry-run            select a friction and write its brief; run no model
  --json               print one JSON object instead of the human report
  -h, --help           print this message

The ledger entry uses `habit/v<version>:<Hx>` as its baseline, so a ruler change
is visible and never enters the eval-score comparison. preScore and postScore
are raw friction counts, not a score; without --recheck the postScore is
`not-rechecked` and an applied run is `applied-unverified`, not `evolved`. A
recheck excludes the repair session it just ran, so that session cannot raise
its own postScore. A better count is `evolved`; an equal count is `evolved-flat`
and is not evidence of improvement. A worse or unreadable count is `rejected`:
nothing is merged or tagged, and the ledger records `applied: false`.
";

const HISTORY_USAGE: &str = "usage: agent-evolution self history [flags]

Prints the append-only evolution ledger for the current repository. Each applied
entry is one generation, and `git diff <old-tag>..<new-tag>` compares the code
that produced two scores.

flags:
  --ledger <file>      ledger to read (default: <data-dir>/evolve/ledger.jsonl)
  --all                include entries from every repository in the ledger
  --json               print one JSON object instead of the human table
  -h, --help           print this message

exit: 0 the ledger was read (an absent ledger is an empty history), 1 the
ledger is corrupt, 2 usage error
";

const REVIEW_USAGE: &str = "usage: agent-evolution self review [flags]

Reads two git refs with `git log` and `git diff --numstat`, then prints the
commits, files, lines, and categories that changed. It also joins each ref to
its evolution-ledger entry, so the recorded score movement and the repair's own
change summary sit next to the diff.

With no flags it compares the previous and latest `evolve/gen-NNNN` tags. The
review is read-only: no checkout, gate, merge, or tag is touched. A score
movement is reported as `better`, `worse`, or `flat` according to the metric's
direction: habit friction counts are lower-is-better; eval pass counts are
higher-is-better. A recorded score is still not proof that the agent improved.

flags:
  --from <ref>         older ref (default: the tag before --to, or the
                       previous generation tag)
  --to <ref>           newer ref (default: the latest generation tag; when
                       --from is given alone, HEAD)
  --ledger <file>      ledger to read (default: <data-dir>/evolve/ledger.jsonl)
  --lang <zh|en>       human output language (default: AGENT_EVOLUTION_LANG, else zh)
  --fail-on-worse      exit 1 after printing the report when any side is worse
  --json               print one JSON object instead of the human report
  -h, --help           print this message

The pair must be ancestral: `--from` has to be in `--to`'s history. A non-tag
`--to` uses the newest evolve/gen-* tag that is actually its ancestor, not the
newest tag in the repository.

exit: 0 the diff and ledger were read, 1 a ref or git command failed or
--fail-on-worse saw a worse generation, 2 usage error
";

const REVIEW_USAGE_ZH: &str = "用法: agent-evolution self review [flags]

读取两个 git ref，用 `git log` 和 `git diff --numstat` 打印提交、文件、行数和分类，
并把两侧对到进化账本，让记录的分数移动和修复自己写的变更说明与 diff 放在一起。

不带参数时比较上一代与最新的 `evolve/gen-NNNN` 标签。只给 `--from` 时比较该 ref 与
`HEAD`；只给 `--to` 时取它前面那个标签，目标是 `HEAD` 时取最新标签。审核只读：不
checkout、不跑门禁、不合并、不打标签。分数按指标方向报“变好”/“变差”/“持平”：
习惯摩擦计数越低越好，评测通过数越高越好。记录下来的分数仍然不是提升的证明。

参数:
  --from <ref>         较旧的 ref（默认：--to 前面的标签，或上一代标签）
  --to <ref>           较新的 ref（默认：最新的代际标签；只给 --from 时是 HEAD）
  --ledger <file>      要读的账本（默认：<data-dir>/evolve/ledger.jsonl）
  --lang <zh|en>       人类可读输出的语言（默认：AGENT_EVOLUTION_LANG，否则 zh）
  --fail-on-worse      打印报告后，只要有一代变差就以 1 退出
  --json               输出一个 JSON 对象，不打印人类报告
  -h, --help           打印这条帮助

两个 ref 必须有祖先关系：`--from` 必须在 `--to` 的历史里。`--to` 不是标签时，
基线取真正位于它历史中的最新 `evolve/gen-*` 标签，而不是仓库里最新的标签。

退出码: 0 diff 和账本都读到了，1 ref 或 git 命令失败，或 --fail-on-worse 看到变差，
2 用法错误
";

const GROW_USAGE: &str = "usage: agent-evolution self grow --from <card> [flags]
Authors one harder general-live card from an existing card, then proves the
growth instead of asserting it:

1. a model writes one new card in an isolated worktree (it may not edit code or
   existing cards);
2. the card's own fixture must pass the offline checks;
3. the new card must fail against the current code;
4. the full old set must still pass (so the failure is the new card, not a
   regression);
5. `self repair` fixes the code and retests the new card;
6. the full old set plus the new card must pass before anything is merged.

Nothing is merged without --apply. A card that already passes is reported as
`already-capable` and is not merged; a card that cannot be repaired is kept as
a worktree proposal.

flags:
  --from <card>        source card id, for example G6 (required)
  --card <file>        replay a prepared card instead of asking the model to
                       author one; the rest of the proof is unchanged
  --model <id>         model for authoring, eval, and repair
  --verify <command>   gate command inside the repair worktree
                       (default: cargo test --offline -p agent-evolution-cli)
  --no-verify          skip the repository gate; both live runs still happen
  --apply              merge the card and repair only after the full set passes
  --no-tag             do not create the local `evolve/gen-NNNN` tag on apply
  --out <dir>          evidence root (default: a new directory under the
                       system temporary directory)
  --ledger <file>      append-only run ledger (default: <data-dir>/evolve/
                       ledger.jsonl)
  --no-ledger          do not read or write the run ledger
  --dry-run            validate the checkout and print the plan; run no model
  --json               print one JSON object instead of the human report
  -h, --help           print this message

exit: 0 the full set passed or a verified proposal is ready, 1 the growth
failed, 2 usage error
";

const CODIFY_USAGE: &str = "usage: agent-evolution self skill --from <card> --name <name> [flags]

Turns one general-live card into a reusable SKILL.md instead of a code patch.
The model writes only skills/<name>/SKILL.md in an isolated worktree; the
command then refuses to merge unless:

1. `agent-evolution skill install` accepts the frontmatter and copies it to a temporary
   root;
2. the body has the four required sections (when to use, procedure,
   verification, pitfalls);
3. the repository verify command passes;
4. with --smoke-card, one real live card passes when the skill is installed in
   an isolated AGENT_EVOLUTION_HOME (so the skill is loaded by the same scanner).

Nothing is merged without --apply.

flags:
  --from <card>        source card id, for example G6 (required)
  --name <name>        skill directory name (required, lowercase slug)
  --model <id>         model for the skill turn and the smoke card
  --smoke-card <id>    run this live card with the skill installed
  --verify <command>   repository gate (default: cargo test --offline -p
                       agent-evolution-cli)
  --no-verify          skip the repository gate
  --apply              commit the skill after every requested check passes
  --no-tag             do not create `evolve/gen-NNNN` on apply
  --out <dir>          evidence root
  --ledger <file>      run ledger (default: <data-dir>/evolve/ledger.jsonl)
  --no-ledger          do not read or write the ledger
  --dry-run            validate the checkout and print the plan; run no model
  --json               print one JSON object instead of the human report
  -h, --help           print this message

exit: 0 the skill passed every requested check or a proposal is ready, 1 the
codify run failed, 2 usage error
";

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Options {
    brief: PathBuf,
    model: String,
    task: Option<String>,
    verify: Option<String>,
    no_verify: bool,
    apply: bool,
    from_habit: bool,
    dry_run: bool,
    json: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RepairReport {
    ok: bool,
    dry_run: bool,
    brief: String,
    task: Option<String>,
    model: String,
    repo: String,
    worktree: String,
    branch: String,
    base: String,
    session: String,
    agent_exit: i32,
    agent_reason: String,
    steps: u64,
    /// Plain-language account of the change, written by the repair turn and
    /// preserved in the report so an `evolved` result never hides what moved.
    #[serde(skip_serializing_if = "Option::is_none")]
    agent_summary: Option<String>,
    changed: bool,
    diffstat: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    patch: Option<String>,
    verify: Check,
    eval: Check,
    applied: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Check {
    command: String,
    ran: bool,
    passed: bool,
    exit_code: Option<i32>,
    tail: String,
    log: Option<String>,
}

impl Check {
    fn skipped(command: impl Into<String>, why: &str) -> Self {
        Self {
            command: command.into(),
            ran: false,
            passed: false,
            exit_code: None,
            tail: why.to_string(),
            log: None,
        }
    }
}

struct ChildReport {
    exit: i32,
    reason: String,
    steps: u64,
    /// The child's final plain-language report. The JSON channel already
    /// carries it as `text`; keeping it here lets the parent show what the
    /// generation changed instead of only a diffstat and `evolved`.
    summary: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CycleReport {
    ok: bool,
    dry_run: bool,
    task: String,
    model: String,
    max_rounds: usize,
    result: String,
    applied: bool,
    run_root: String,
    rounds: Vec<CycleRound>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CycleRound {
    round: usize,
    eval_exit: i32,
    eval_passed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    brief: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    eval_log: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repair_exit: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repair_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repair: Option<Value>,
}

struct CycleOptions {
    task: String,
    model: String,
    rounds: usize,
    verify: Option<String>,
    no_verify: bool,
    apply: bool,
    dry_run: bool,
    json: bool,
    out: Option<PathBuf>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EvolveReport {
    ok: bool,
    dry_run: bool,
    baseline: String,
    baseline_recorded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    baseline_log: Option<String>,
    model: String,
    max_rounds: usize,
    result: String,
    applied: bool,
    run_root: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    ledger: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    best_before: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    generation: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tag: Option<String>,
    rounds: Vec<EvolveRound>,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct EvolveRound {
    round: usize,
    eval_exit: i32,
    eval_passed: bool,
    score: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    failed_task: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    brief: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    eval_log: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repair_exit: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repair_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repair: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    post_eval_exit: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    post_eval_passed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    post_score: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    post_eval_log: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    generation: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tag: Option<String>,
    result: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    commit: Option<String>,
    applied: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EvolveLedgerEntry {
    recorded_at: String,
    repo: String,
    baseline: String,
    model: String,
    commit: String,
    pre_score: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    post_score: Option<String>,
    result: String,
    applied: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    failed_task: Option<String>,
    /// For a habit repair, the friction id (`H1`…`H5`). Absent for eval cards.
    #[serde(skip_serializing_if = "Option::is_none")]
    friction: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    generation: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tag: Option<String>,
    run_root: String,
}

#[derive(Debug, Serialize)]
struct ReviewCommit {
    hash: String,
    subject: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewFile {
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    additions: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    deletions: Option<u64>,
    category: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewCategory {
    name: String,
    files: usize,
    additions: u64,
    deletions: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewGeneration {
    label: String,
    ref_name: String,
    commit: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    recorded_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    baseline: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pre_score: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    post_score: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    applied: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent_summary: Option<String>,
    /// `better`, `worse`, `flat`, `unknown`, or `unrecorded`.
    verdict: String,
    /// `lower-is-better` for raw friction counts, `higher-is-better` for eval
    /// pass counts, `unknown` when the ledger gave no comparable pair.
    direction: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewReport {
    ok: bool,
    worse: usize,
    fail_on_worse: bool,
    repo: String,
    from: String,
    to: String,
    from_commit: String,
    to_commit: String,
    commits: Vec<ReviewCommit>,
    stat: String,
    files: Vec<ReviewFile>,
    categories: Vec<ReviewCategory>,
    generations: Vec<ReviewGeneration>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ledger: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ledger_error: Option<String>,
}

struct ReviewOptions {
    from: Option<String>,
    to: Option<String>,
    ledger: Option<PathBuf>,
    lang: ReviewLang,
    fail_on_worse: bool,
    json: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReviewLang {
    Zh,
    En,
}

struct EvolveOptions {
    baseline: Option<PathBuf>,
    model: String,
    rounds: usize,
    verify: Option<String>,
    no_verify: bool,
    apply: bool,
    restore: bool,
    tag: bool,
    dry_run: bool,
    json: bool,
    out: Option<PathBuf>,
    ledger: Option<PathBuf>,
    no_ledger: bool,
}

struct EvalRun {
    exit: i32,
    log: String,
}

struct GrowOptions {
    from: String,
    card: Option<PathBuf>,
    model: String,
    verify: Option<String>,
    no_verify: bool,
    apply: bool,
    tag: bool,
    dry_run: bool,
    json: bool,
    out: Option<PathBuf>,
    ledger: Option<PathBuf>,
    no_ledger: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GrowReport {
    ok: bool,
    dry_run: bool,
    from_card: String,
    new_card: String,
    model: String,
    repo: String,
    worktree: String,
    branch: String,
    base: String,
    session: String,
    agent_exit: i32,
    agent_reason: String,
    steps: u64,
    card_path: Option<String>,
    card_commit: Option<String>,
    offline: Check,
    live: Check,
    #[serde(skip_serializing_if = "Option::is_none")]
    pre_full: Option<Check>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pre_score: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repair_exit: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repair_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repair: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    post_full: Option<Check>,
    #[serde(skip_serializing_if = "Option::is_none")]
    post_score: Option<String>,
    result: String,
    applied: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    generation: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ledger: Option<String>,
    run_root: String,
}

struct CodifyOptions {
    from: String,
    name: String,
    model: String,
    smoke_card: Option<String>,
    verify: Option<String>,
    no_verify: bool,
    apply: bool,
    tag: bool,
    dry_run: bool,
    json: bool,
    out: Option<PathBuf>,
    ledger: Option<PathBuf>,
    no_ledger: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CodifyReport {
    ok: bool,
    dry_run: bool,
    from_card: String,
    name: String,
    model: String,
    repo: String,
    worktree: String,
    branch: String,
    base: String,
    session: String,
    agent_exit: i32,
    agent_reason: String,
    steps: u64,
    skill_path: Option<String>,
    skill_commit: Option<String>,
    install: Check,
    verify: Check,
    #[serde(skip_serializing_if = "Option::is_none")]
    smoke: Option<Check>,
    result: String,
    applied: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    generation: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ledger: Option<String>,
    run_root: String,
}

pub fn run(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    let Some(command) = args.first().map(String::as_str) else {
        write_usage(stderr);
        return EXIT_USAGE;
    };
    match command {
        "-h" | "--help" | "help" => {
            let _ = stdout.write_all(USAGE.as_bytes());
            EXIT_OK
        }
        "repair" => repair::repair(&args[1..], stdout, stderr),
        "cycle" => cycle(&args[1..], stdout, stderr),
        "evolve" => evolve(&args[1..], stdout, stderr),
        "grow" => grow(&args[1..], stdout, stderr),
        "skill" => codify(&args[1..], stdout, stderr),
        "habit" => {
            if args[1..].iter().any(|arg| arg == "--evolve") {
                habit::habit_evolve(&args[1..], stdout, stderr)
            } else {
                crate::habit::run(&args[1..], stdout, stderr)
            }
        }
        "history" => review::history(&args[1..], stdout, stderr),
        "review" => review::review(&args[1..], stdout, stderr),
        other => {
            let _ = writeln!(stderr, "agent-evolution self: unknown command {other:?}");
            write_usage(stderr);
            EXIT_USAGE
        }
    }
}

fn write_usage(stderr: &mut dyn Write) {
    let _ = writeln!(stderr, "{}", USAGE.trim_end());
}

fn parse(args: &[String], stderr: &mut dyn Write) -> Result<Options, i32> {
    let mut brief: Option<PathBuf> = None;
    let mut model = String::new();
    let mut task: Option<String> = None;
    let mut verify: Option<String> = None;
    let mut no_verify = false;
    let mut apply = false;
    let mut from_habit = false;
    let mut dry_run = false;
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        index += 1;
        match arg.as_str() {
            "--model" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --model needs a value\n\n{USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                model = value.clone();
                index += 1;
            }
            "--task" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --task needs a value\n\n{USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                if value.trim().is_empty() {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --task needs a value\n\n{USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                if task.is_some() {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: only one --task may be given\n\n{USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                task = Some(value.clone());
                index += 1;
            }
            "--verify" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --verify needs a command\n\n{USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                if value.trim().is_empty() {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --verify needs a command\n\n{USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                verify = Some(value.clone());
                index += 1;
            }
            "--no-verify" => no_verify = true,
            "--from-habit" => from_habit = true,
            "--apply" => apply = true,
            "--dry-run" => dry_run = true,
            "--json" => json = true,
            "-h" | "--help" => {
                let _ = writeln!(stderr, "{}", USAGE.trim_end());
                return Err(EXIT_OK);
            }
            other if other.starts_with('-') => {
                let _ = writeln!(
                    stderr,
                    "agent-evolution self: unknown flag {other:?}\n\n{USAGE}"
                );
                return Err(EXIT_USAGE);
            }
            other => {
                if brief.is_some() {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: unexpected argument {:?}\n\n{USAGE}",
                        one_line(other)
                    );
                    return Err(EXIT_USAGE);
                }
                brief = Some(PathBuf::from(other));
            }
        }
    }
    if no_verify && verify.is_some() {
        let _ = writeln!(
            stderr,
            "agent-evolution self: --no-verify and --verify cannot be combined\n\n{USAGE}"
        );
        return Err(EXIT_USAGE);
    }
    let Some(brief) = brief else {
        let _ = writeln!(
            stderr,
            "agent-evolution self: repair needs a brief directory\n\n{USAGE}"
        );
        return Err(EXIT_USAGE);
    };
    Ok(Options {
        brief,
        model,
        task,
        verify,
        no_verify,
        apply,
        from_habit,
        dry_run,
        json,
    })
}

fn parse_cycle(args: &[String], stderr: &mut dyn Write) -> Result<CycleOptions, i32> {
    let mut task: Option<String> = None;
    let mut model = String::new();
    let mut rounds = 1usize;
    let mut verify: Option<String> = None;
    let mut no_verify = false;
    let mut apply = false;
    let mut dry_run = false;
    let mut json = false;
    let mut out: Option<PathBuf> = None;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        index += 1;
        match arg.as_str() {
            "--task" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --task needs a value\n\n{CYCLE_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                if value.trim().is_empty() || task.is_some() {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: exactly one non-empty --task is required\n\n{CYCLE_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                task = Some(value.clone());
                index += 1;
            }
            "--model" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --model needs a value\n\n{CYCLE_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                model = value.clone();
                index += 1;
            }
            "--rounds" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --rounds needs a value\n\n{CYCLE_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                let Ok(parsed) = value.parse::<usize>() else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --rounds must be an integer from 1 to 5\n\n{CYCLE_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                if !(1..=5).contains(&parsed) {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --rounds must be from 1 to 5\n\n{CYCLE_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                rounds = parsed;
                index += 1;
            }
            "--verify" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --verify needs a command\n\n{CYCLE_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                if value.trim().is_empty() {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --verify needs a command\n\n{CYCLE_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                verify = Some(value.clone());
                index += 1;
            }
            "--out" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --out needs a directory\n\n{CYCLE_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                if value.trim().is_empty() {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --out needs a directory\n\n{CYCLE_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                out = Some(PathBuf::from(value));
                index += 1;
            }
            "--no-verify" => no_verify = true,
            "--apply" => apply = true,
            "--dry-run" => dry_run = true,
            "--json" => json = true,
            "-h" | "--help" => {
                let _ = writeln!(stderr, "{}", CYCLE_USAGE.trim_end());
                return Err(EXIT_OK);
            }
            other if other.starts_with('-') => {
                let _ = writeln!(
                    stderr,
                    "agent-evolution self: unknown flag {other:?}\n\n{CYCLE_USAGE}"
                );
                return Err(EXIT_USAGE);
            }
            other => {
                let _ = writeln!(
                    stderr,
                    "agent-evolution self: unexpected argument {:?}\n\n{CYCLE_USAGE}",
                    one_line(other)
                );
                return Err(EXIT_USAGE);
            }
        }
    }
    if no_verify && verify.is_some() {
        let _ = writeln!(
            stderr,
            "agent-evolution self: --no-verify and --verify cannot be combined\n\n{CYCLE_USAGE}"
        );
        return Err(EXIT_USAGE);
    }
    let Some(task) = task else {
        let _ = writeln!(
            stderr,
            "agent-evolution self: cycle needs --task <id>, for example --task G6\n\n{CYCLE_USAGE}"
        );
        return Err(EXIT_USAGE);
    };
    Ok(CycleOptions {
        task,
        model,
        rounds,
        verify,
        no_verify,
        apply,
        dry_run,
        json,
        out,
    })
}

fn parse_evolve(args: &[String], stderr: &mut dyn Write) -> Result<EvolveOptions, i32> {
    let mut baseline: Option<PathBuf> = None;
    let mut model = String::new();
    let mut rounds = 1usize;
    let mut verify: Option<String> = None;
    let mut no_verify = false;
    let mut apply = false;
    let mut restore = false;
    let mut tag = true;
    let mut dry_run = false;
    let mut json = false;
    let mut out: Option<PathBuf> = None;
    let mut ledger: Option<PathBuf> = None;
    let mut no_ledger = false;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        index += 1;
        match arg.as_str() {
            "--baseline" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --baseline needs a file\n\n{EVOLVE_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                if value.trim().is_empty() || baseline.is_some() {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: exactly one non-empty --baseline is required\n\n{EVOLVE_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                baseline = Some(PathBuf::from(value));
                index += 1;
            }
            "--model" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --model needs a value\n\n{EVOLVE_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                model = value.clone();
                index += 1;
            }
            "--rounds" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --rounds needs a value\n\n{EVOLVE_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                let Ok(parsed) = value.parse::<usize>() else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --rounds must be an integer from 1 to 5\n\n{EVOLVE_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                if !(1..=5).contains(&parsed) {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --rounds must be from 1 to 5\n\n{EVOLVE_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                rounds = parsed;
                index += 1;
            }
            "--verify" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --verify needs a command\n\n{EVOLVE_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                if value.trim().is_empty() {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --verify needs a command\n\n{EVOLVE_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                verify = Some(value.clone());
                index += 1;
            }
            "--out" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --out needs a directory\n\n{EVOLVE_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                if value.trim().is_empty() {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --out needs a directory\n\n{EVOLVE_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                out = Some(PathBuf::from(value));
                index += 1;
            }
            "--ledger" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --ledger needs a file\n\n{EVOLVE_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                if value.trim().is_empty() {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --ledger needs a file\n\n{EVOLVE_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                ledger = Some(PathBuf::from(value));
                index += 1;
            }
            "--no-ledger" => no_ledger = true,
            "--no-verify" => no_verify = true,
            "--apply" => apply = true,
            "--restore" => restore = true,
            "--no-tag" => tag = false,
            "--dry-run" => dry_run = true,
            "--json" => json = true,
            "-h" | "--help" => {
                let _ = writeln!(stderr, "{}", EVOLVE_USAGE.trim_end());
                return Err(EXIT_OK);
            }
            other if other.starts_with('-') => {
                let _ = writeln!(
                    stderr,
                    "agent-evolution self: unknown flag {other:?}\n\n{EVOLVE_USAGE}"
                );
                return Err(EXIT_USAGE);
            }
            other => {
                let _ = writeln!(
                    stderr,
                    "agent-evolution self: unexpected argument {:?}\n\n{EVOLVE_USAGE}",
                    one_line(other)
                );
                return Err(EXIT_USAGE);
            }
        }
    }
    if no_verify && verify.is_some() {
        let _ = writeln!(
            stderr,
            "agent-evolution self: --no-verify and --verify cannot be combined\n\n{EVOLVE_USAGE}"
        );
        return Err(EXIT_USAGE);
    }
    if no_ledger && ledger.is_some() {
        let _ = writeln!(
            stderr,
            "agent-evolution self: --no-ledger and --ledger cannot be combined\n\n{EVOLVE_USAGE}"
        );
        return Err(EXIT_USAGE);
    }
    // The default baseline is derived from the repository in `evolve`, so an
    // omitted --baseline means "use the per-repository default", not a usage
    // error.
    Ok(EvolveOptions {
        baseline,
        model,
        rounds,
        verify,
        no_verify,
        apply,
        restore,
        tag,
        dry_run,
        json,
        out,
        ledger,
        no_ledger,
    })
}

fn parse_grow(args: &[String], stderr: &mut dyn Write) -> Result<GrowOptions, i32> {
    let mut from: Option<String> = None;
    let mut card: Option<PathBuf> = None;
    let mut model = String::new();
    let mut verify: Option<String> = None;
    let mut no_verify = false;
    let mut apply = false;
    let mut tag = true;
    let mut dry_run = false;
    let mut json = false;
    let mut out: Option<PathBuf> = None;
    let mut ledger: Option<PathBuf> = None;
    let mut no_ledger = false;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        index += 1;
        match arg.as_str() {
            "--from" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --from needs a card id\n\n{GROW_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                if value.trim().is_empty() || from.is_some() {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: exactly one non-empty --from is required\n\n{GROW_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                from = Some(value.clone());
                index += 1;
            }
            "--card" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --card needs a JSON card file\n\n{GROW_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                if value.trim().is_empty() || card.is_some() {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: exactly one non-empty --card is allowed\n\n{GROW_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                card = Some(PathBuf::from(value));
                index += 1;
            }
            "--model" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --model needs a value\n\n{GROW_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                model = value.clone();
                index += 1;
            }
            "--verify" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --verify needs a command\n\n{GROW_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                if value.trim().is_empty() {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --verify needs a command\n\n{GROW_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                verify = Some(value.clone());
                index += 1;
            }
            "--out" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --out needs a directory\n\n{GROW_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                if value.trim().is_empty() {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --out needs a directory\n\n{GROW_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                out = Some(PathBuf::from(value));
                index += 1;
            }
            "--ledger" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --ledger needs a file\n\n{GROW_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                if value.trim().is_empty() {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --ledger needs a file\n\n{GROW_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                ledger = Some(PathBuf::from(value));
                index += 1;
            }
            "--no-ledger" => no_ledger = true,
            "--no-verify" => no_verify = true,
            "--apply" => apply = true,
            "--no-tag" => tag = false,
            "--dry-run" => dry_run = true,
            "--json" => json = true,
            "-h" | "--help" => {
                let _ = writeln!(stderr, "{}", GROW_USAGE.trim_end());
                return Err(EXIT_OK);
            }
            other if other.starts_with('-') => {
                let _ = writeln!(
                    stderr,
                    "agent-evolution self: unknown flag {other:?}\n\n{GROW_USAGE}"
                );
                return Err(EXIT_USAGE);
            }
            other => {
                let _ = writeln!(
                    stderr,
                    "agent-evolution self: unexpected argument {:?}\n\n{GROW_USAGE}",
                    one_line(other)
                );
                return Err(EXIT_USAGE);
            }
        }
    }
    if no_verify && verify.is_some() {
        let _ = writeln!(
            stderr,
            "agent-evolution self: --no-verify and --verify cannot be combined\n\n{GROW_USAGE}"
        );
        return Err(EXIT_USAGE);
    }
    if no_ledger && ledger.is_some() {
        let _ = writeln!(
            stderr,
            "agent-evolution self: --no-ledger and --ledger cannot be combined\n\n{GROW_USAGE}"
        );
        return Err(EXIT_USAGE);
    }
    let Some(from) = from else {
        let _ = writeln!(
            stderr,
            "agent-evolution self: grow needs --from <card>\n\n{GROW_USAGE}"
        );
        return Err(EXIT_USAGE);
    };
    Ok(GrowOptions {
        from,
        card,
        model,
        verify,
        no_verify,
        apply,
        tag,
        dry_run,
        json,
        out,
        ledger,
        no_ledger,
    })
}

fn parse_codify(args: &[String], stderr: &mut dyn Write) -> Result<CodifyOptions, i32> {
    let mut from: Option<String> = None;
    let mut name: Option<String> = None;
    let mut model = String::new();
    let mut smoke_card: Option<String> = None;
    let mut verify: Option<String> = None;
    let mut no_verify = false;
    let mut apply = false;
    let mut tag = true;
    let mut dry_run = false;
    let mut json = false;
    let mut out: Option<PathBuf> = None;
    let mut ledger: Option<PathBuf> = None;
    let mut no_ledger = false;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        index += 1;
        match arg.as_str() {
            "--from" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --from needs a card id\n\n{CODIFY_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                if value.trim().is_empty() || from.is_some() {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: exactly one non-empty --from is required\n\n{CODIFY_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                from = Some(value.clone());
                index += 1;
            }
            "--name" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --name needs a value\n\n{CODIFY_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                if value.trim().is_empty() || name.is_some() {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: exactly one non-empty --name is required\n\n{CODIFY_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                name = Some(value.clone());
                index += 1;
            }
            "--model" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --model needs a value\n\n{CODIFY_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                model = value.clone();
                index += 1;
            }
            "--smoke-card" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --smoke-card needs a card id\n\n{CODIFY_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                smoke_card = Some(value.clone());
                index += 1;
            }
            "--verify" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --verify needs a command\n\n{CODIFY_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                if value.trim().is_empty() {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --verify needs a command\n\n{CODIFY_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                verify = Some(value.clone());
                index += 1;
            }
            "--out" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --out needs a directory\n\n{CODIFY_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                if value.trim().is_empty() {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --out needs a directory\n\n{CODIFY_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                out = Some(PathBuf::from(value));
                index += 1;
            }
            "--ledger" => {
                let Some(value) = args.get(index) else {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --ledger needs a file\n\n{CODIFY_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                };
                if value.trim().is_empty() {
                    let _ = writeln!(
                        stderr,
                        "agent-evolution self: --ledger needs a file\n\n{CODIFY_USAGE}"
                    );
                    return Err(EXIT_USAGE);
                }
                ledger = Some(PathBuf::from(value));
                index += 1;
            }
            "--no-ledger" => no_ledger = true,
            "--no-verify" => no_verify = true,
            "--apply" => apply = true,
            "--no-tag" => tag = false,
            "--dry-run" => dry_run = true,
            "--json" => json = true,
            "-h" | "--help" => {
                let _ = writeln!(stderr, "{}", CODIFY_USAGE.trim_end());
                return Err(EXIT_OK);
            }
            other if other.starts_with('-') => {
                let _ = writeln!(
                    stderr,
                    "agent-evolution self: unknown flag {other:?}\n\n{CODIFY_USAGE}"
                );
                return Err(EXIT_USAGE);
            }
            other => {
                let _ = writeln!(
                    stderr,
                    "agent-evolution self: unexpected argument {:?}\n\n{CODIFY_USAGE}",
                    one_line(other)
                );
                return Err(EXIT_USAGE);
            }
        }
    }
    if no_verify && verify.is_some() {
        let _ = writeln!(
            stderr,
            "agent-evolution self: --no-verify and --verify cannot be combined\n\n{CODIFY_USAGE}"
        );
        return Err(EXIT_USAGE);
    }
    if no_ledger && ledger.is_some() {
        let _ = writeln!(
            stderr,
            "agent-evolution self: --no-ledger and --ledger cannot be combined\n\n{CODIFY_USAGE}"
        );
        return Err(EXIT_USAGE);
    }
    let (Some(from), Some(name)) = (from, name) else {
        let _ = writeln!(
            stderr,
            "agent-evolution self: skill needs --from <card> and --name <name>\n\n{CODIFY_USAGE}"
        );
        return Err(EXIT_USAGE);
    };
    if !name
        .chars()
        .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
    {
        let _ = writeln!(
            stderr,
            "agent-evolution self: --name must be a lowercase ASCII slug\n\n{CODIFY_USAGE}"
        );
        return Err(EXIT_USAGE);
    }
    Ok(CodifyOptions {
        from,
        name,
        model,
        smoke_card,
        verify,
        no_verify,
        apply,
        tag,
        dry_run,
        json,
        out,
        ledger,
        no_ledger,
    })
}

fn evolve(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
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

fn grow(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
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

fn codify(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        let _ = stdout.write_all(CODIFY_USAGE.as_bytes());
        return EXIT_OK;
    }
    let options = match parse_codify(args, stderr) {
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
            .join("agent-evolution-codify")
            .join(&run_id)
    });
    let worktree = run_root.join("worktree");
    let branch = format!("agent-evolution-codify-{run_id}");
    let session = format!("s_skill_{}", run_id.replace([':', '+'], "-"));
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
    let mut report = CodifyReport {
        ok: false,
        dry_run: options.dry_run,
        from_card: options.from.clone(),
        name: options.name.clone(),
        model: model.clone(),
        repo: repo.display().to_string(),
        worktree: worktree.display().to_string(),
        branch: branch.clone(),
        base: base.clone(),
        session: session.clone(),
        agent_exit: 0,
        agent_reason: "not-run".to_string(),
        steps: 0,
        skill_path: None,
        skill_commit: None,
        install: Check::skipped("", "not-run"),
        verify: Check::skipped("", "not-run"),
        smoke: None,
        result: "dry-run".to_string(),
        applied: false,
        generation: None,
        tag: None,
        ledger: ledger.as_ref().map(|path| path.display().to_string()),
        run_root: run_root.display().to_string(),
    };
    if options.dry_run {
        report.ok = true;
        return render_codify(options.json, &report, stdout, stderr);
    }
    if model.trim().is_empty() {
        report.result = "no-model".to_string();
        let _ = writeln!(
            stderr,
            "agent-evolution self: skill needs a model; pass --model"
        );
        return render_codify(options.json, &report, stdout, stderr);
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
    let prompt = codify_prompt(&worktree, &options.from, &options.name);
    let child = match run_repair_turn(&worktree, &session, &model, &prompt) {
        Ok(report) => report,
        Err(message) => {
            report.result = "author-failed".to_string();
            let _ = writeln!(stderr, "agent-evolution self: skill turn: {message}");
            let _ = writeln!(
                stderr,
                "agent-evolution self: worktree kept at {}",
                worktree.display()
            );
            return render_codify(options.json, &report, stdout, stderr);
        }
    };
    report.agent_exit = child.exit;
    report.agent_reason = child.reason;
    report.steps = child.steps;

    let skill_relative = format!("skills/{}", options.name);
    let skill_dir = worktree.join(&skill_relative);
    let skill_file = skill_dir.join("SKILL.md");
    let status = git_text(&worktree, &["status", "--porcelain"]).unwrap_or_default();
    let only_skill = status.lines().all(|line| {
        let line = line.trim();
        line.is_empty()
            || line == format!("?? {skill_relative}/")
            || line == format!("?? {skill_relative}")
            || line == format!("?? {skill_relative}/SKILL.md")
    });
    if !skill_file.is_file() || !only_skill {
        report.result = "scope-violation".to_string();
        let _ = writeln!(
            stderr,
            "agent-evolution self: the skill turn did not leave exactly one skill at {skill_relative}/SKILL.md"
        );
        let _ = writeln!(stderr, "agent-evolution self: status:\n{status}");
        return render_codify(options.json, &report, stdout, stderr);
    }
    let body = match fs::read_to_string(&skill_file) {
        Ok(body) => body,
        Err(err) => {
            report.result = "skill-error".to_string();
            let _ = writeln!(stderr, "agent-evolution self: read skill: {err}");
            return render_codify(options.json, &report, stdout, stderr);
        }
    };
    let missing: Vec<&str> = [
        "## When to use",
        "## Procedure",
        "## Verification",
        "## Pitfalls",
    ]
    .into_iter()
    .filter(|heading| !body.contains(heading))
    .collect();
    if !missing.is_empty() {
        report.result = "invalid-skill".to_string();
        let _ = writeln!(
            stderr,
            "agent-evolution self: skill is missing required sections: {}",
            missing.join(", ")
        );
        return render_codify(options.json, &report, stdout, stderr);
    }
    report.skill_path = Some(skill_file.display().to_string());

    let install_root = run_root.join("installed");
    let install = run_skill_install(&worktree, &skill_dir, &install_root);
    report.install = install;
    if !report.install.passed {
        report.result = "invalid-skill".to_string();
        return render_codify(options.json, &report, stdout, stderr);
    }

    let verify_command = options
        .verify
        .clone()
        .unwrap_or_else(|| "cargo test --offline -p agent-evolution-cli".to_string());
    let verify = if options.no_verify {
        Check::skipped(verify_command, "not-run (--no-verify)")
    } else {
        run_check(&worktree, &verify_command, &run_root.join("verify.log"))
    };
    report.verify = verify;
    if !report.verify.passed {
        report.result = "verify-failed".to_string();
        return render_codify(options.json, &report, stdout, stderr);
    }

    if let Some(card) = &options.smoke_card {
        let home = match prepare_skill_home(&run_root.join("home"), &skill_dir, &options.name) {
            Ok(home) => home,
            Err(message) => {
                report.result = "smoke-failed".to_string();
                report.smoke = Some(Check::skipped("", &message));
                return render_codify(options.json, &report, stdout, stderr);
            }
        };
        let target = repair_eval_target(&repo);
        let smoke = run_eval_card_with_home(
            &worktree,
            &target,
            card,
            &model,
            &home,
            &run_root.join("smoke.log"),
        );
        report.smoke = Some(smoke);
        if report.smoke.as_ref().map(|check| check.passed) != Some(true) {
            report.result = "smoke-failed".to_string();
            return render_codify(options.json, &report, stdout, stderr);
        }
    }

    if options.apply {
        if let Err(message) = git_text(&worktree, &["add", &skill_relative]) {
            report.result = "commit-failed".to_string();
            let _ = writeln!(stderr, "agent-evolution self: git add: {message}");
            return render_codify(options.json, &report, stdout, stderr);
        }
        if let Err(message) = git_text(
            &worktree,
            &["commit", "-m", &format!("skill: 固化 {}", options.name)],
        ) {
            report.result = "commit-failed".to_string();
            let _ = writeln!(stderr, "agent-evolution self: git commit: {message}");
            return render_codify(options.json, &report, stdout, stderr);
        }
        report.skill_commit = git_text(&worktree, &["rev-parse", "HEAD"]).ok();
        if let Err(message) = apply_repair(&repo, &worktree, &branch, &base) {
            report.result = "apply-failed".to_string();
            let _ = writeln!(stderr, "agent-evolution self: apply: {message}");
            return render_codify(options.json, &report, stdout, stderr);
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
                    return render_codify(options.json, &report, stdout, stderr);
                }
            }
        }
        report.result = "codified".to_string();
        report.ok = true;
    } else {
        report.result = "proposal".to_string();
        report.ok = true;
    }

    if let Some(path) = &ledger {
        let commit = if report.applied {
            git_text(&repo, &["rev-parse", "HEAD"]).unwrap_or_else(|_| base.clone())
        } else {
            report.skill_commit.clone().unwrap_or_else(|| base.clone())
        };
        let entry = EvolveLedgerEntry {
            recorded_at: agent_evolution_market::store::now_rfc3339(),
            repo: repo.display().to_string(),
            baseline: "skill".to_string(),
            model: model.clone(),
            commit,
            pre_score: "-".to_string(),
            post_score: None,
            result: report.result.clone(),
            applied: report.applied,
            failed_task: None,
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
    render_codify(options.json, &report, stdout, stderr)
}

fn cycle(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        let _ = stdout.write_all(CYCLE_USAGE.as_bytes());
        return EXIT_OK;
    }
    let options = match parse_cycle(args, stderr) {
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
            .join("agent-evolution-cycle")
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

    if options.dry_run {
        let report = CycleReport {
            ok: true,
            dry_run: true,
            task: options.task.clone(),
            model,
            max_rounds: options.rounds,
            result: "dry-run".to_string(),
            applied: false,
            run_root: run_root.display().to_string(),
            rounds: Vec::new(),
        };
        return render_cycle(options.json, &report, stdout, stderr);
    }

    if let Err(err) = fs::create_dir_all(&run_root) {
        let _ = writeln!(
            stderr,
            "agent-evolution self: cannot create {}: {err}",
            run_root.display()
        );
        return EXIT_FAILURE;
    }
    // The eval child runs with the repository as its working directory. Make
    // the evidence root absolute before passing it down, or a relative --out
    // would be resolved against the repository instead of the caller. Do not
    // canonicalize: on Windows that adds a `\\?\` verbatim prefix to every
    // report path, which is valid but unreadable.
    let run_root = if run_root.is_absolute() {
        run_root
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(&run_root))
            .unwrap_or(run_root)
    };

    let mut report = CycleReport {
        ok: false,
        dry_run: false,
        task: options.task.clone(),
        model: model.clone(),
        max_rounds: options.rounds,
        result: "rounds-exhausted".to_string(),
        applied: false,
        run_root: run_root.display().to_string(),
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

        let eval = run_cycle_eval(&round_root, &options.task, &model, &repo);
        let passed = eval.exit == 0;
        let brief = if passed {
            None
        } else {
            latest_brief(&round_root)
        };
        let mut row = CycleRound {
            round,
            eval_exit: eval.exit,
            eval_passed: passed,
            brief: brief.as_ref().map(|path| path.display().to_string()),
            eval_log: Some(eval.log),
            repair_exit: None,
            repair_error: None,
            repair: None,
        };

        if passed {
            report.result = "passed".to_string();
            report.ok = true;
            report.rounds.push(row);
            break;
        }

        let Some(brief) = brief else {
            report.result = "eval-failed".to_string();
            report.ok = false;
            report.rounds.push(row);
            break;
        };

        let repair_args = cycle_repair_args(
            &brief,
            &options.task,
            &model,
            options.verify.as_deref(),
            options.no_verify,
            options.apply,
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
        let applied = repair_json
            .as_ref()
            .and_then(|value| value.get("applied"))
            .and_then(Value::as_bool)
            .unwrap_or(false);

        row.repair_exit = Some(repair_exit);
        row.repair = repair_json;
        if !repair_ok {
            let text = String::from_utf8_lossy(&repair_err);
            let text = text.trim();
            if !text.is_empty() {
                row.repair_error = Some(tail_chars(text, 600));
            }
        }
        report.rounds.push(row);

        if !repair_ok {
            report.result = "repair-failed".to_string();
            report.ok = false;
            break;
        }
        if !applied {
            if options.apply {
                report.result = "apply-failed".to_string();
                report.ok = false;
                break;
            }
            report.result = "proposal".to_string();
            report.ok = true;
            break;
        }

        report.applied = true;
        report.result = "repaired".to_string();
        report.ok = true;
    }

    render_cycle(options.json, &report, stdout, stderr)
}

fn cycle_repair_args(
    brief: &Path,
    task: &str,
    model: &str,
    verify: Option<&str>,
    no_verify: bool,
    apply: bool,
) -> Vec<String> {
    // `cycle` calls the `repair` function directly, not the CLI dispatcher, so
    // the vector must start with the brief rather than the `repair` command.
    let mut args: Vec<String> = vec![
        brief.display().to_string(),
        "--task".to_string(),
        task.to_string(),
        "--json".to_string(),
    ];
    if !model.is_empty() {
        args.push("--model".to_string());
        args.push(model.to_string());
    }
    if no_verify {
        args.push("--no-verify".to_string());
    } else if let Some(verify) = verify {
        args.push("--verify".to_string());
        args.push(verify.to_string());
    }
    if apply {
        args.push("--apply".to_string());
    }
    args
}

fn run_full_eval(
    repo: &Path,
    round_root: &Path,
    baseline: &Path,
    model: &str,
    target: &Path,
) -> EvalRun {
    run_eval(repo, round_root, baseline, model, target, true, true)
}

fn run_baseline_eval(
    repo: &Path,
    root: &Path,
    baseline: &Path,
    model: &str,
    target: &Path,
) -> EvalRun {
    run_eval(repo, root, baseline, model, target, false, false)
}

fn run_eval(
    repo: &Path,
    round_root: &Path,
    baseline: &Path,
    model: &str,
    target: &Path,
    gate: bool,
    brief: bool,
) -> EvalRun {
    let log_path = round_root.join("eval.log");
    let json_path = round_root.join("eval.json");
    let mut command = Command::new("cargo");
    command.current_dir(repo);
    let shown = if repo.join("crates").join("cli").join("Cargo.toml").is_file() {
        command.arg("run").arg("--target-dir").arg(target).args([
            "-q",
            "-p",
            "agent-evolution-cli",
            "--",
        ]);
        format!(
            "cargo run --target-dir {} -q -p agent-evolution-cli -- ",
            target.display()
        )
    } else {
        let Ok(exe) = std::env::current_exe() else {
            let message = "cannot locate current executable\n";
            let _ = fs::write(&log_path, message);
            return EvalRun {
                exit: EXIT_FAILURE,
                log: log_path.display().to_string(),
            };
        };
        command = Command::new(&exe);
        command.current_dir(repo);
        format!("{} ", exe.display())
    };
    command
        .arg("eval")
        .arg("--general")
        .arg("--live")
        .arg("--baseline")
        .arg(baseline)
        .arg("--history")
        .arg(round_root.join("history"));
    if gate {
        command.arg("--gate");
    }
    if brief {
        command.arg("--brief").arg(round_root).arg("--keep");
    }
    command.arg("--json");
    if !model.is_empty() {
        command.arg("--model").arg(model);
    }
    let displayed = format!(
        "{shown}eval --general --live --baseline {}{} --history {}{} --json{}",
        baseline.display(),
        if gate { " --gate" } else { "" },
        round_root.join("history").display(),
        if brief {
            format!(" --brief {} --keep", round_root.display())
        } else {
            String::new()
        },
        if model.is_empty() {
            String::new()
        } else {
            format!(" --model {model}")
        }
    );
    let output = command.output();
    match output {
        Ok(output) => {
            let _ = fs::write(&json_path, &output.stdout);
            let log = format!(
                "$ {displayed}\nexit: {}\n\n--- stdout ---\n{}\n--- stderr ---\n{}",
                output.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            let _ = fs::write(&log_path, log);
            EvalRun {
                exit: output.status.code().unwrap_or(EXIT_FAILURE),
                log: log_path.display().to_string(),
            }
        }
        Err(err) => {
            let message = format!("cannot run {shown}: {err}\n");
            let _ = fs::write(&log_path, &message);
            EvalRun {
                exit: EXIT_FAILURE,
                log: log_path.display().to_string(),
            }
        }
    }
}

fn eval_summary(path: &Path) -> (String, Option<String>) {
    let Ok(body) = fs::read_to_string(path) else {
        return ("?".to_string(), None);
    };
    let Ok(doc) = serde_json::from_str::<Value>(&body) else {
        return ("?".to_string(), None);
    };
    let passed = doc.get("passed").and_then(Value::as_u64).unwrap_or(0);
    let total = doc.get("total").and_then(Value::as_u64).unwrap_or(0);
    let failed = doc
        .get("tasks")
        .and_then(Value::as_array)
        .and_then(|tasks| {
            tasks.iter().find(|task| {
                task.get("passed")
                    .and_then(Value::as_bool)
                    .map(|passed| !passed)
                    .unwrap_or(false)
            })
        })
        .and_then(|task| task.get("id"))
        .and_then(Value::as_str)
        .map(str::to_string);
    (format!("{passed}/{total}"), failed)
}

fn strictly_stronger(before: &str, after: &str) -> bool {
    match (parse_score(before), parse_score(after)) {
        (Some((before_passed, before_total)), Some((after_passed, after_total))) => {
            after_total == before_total && after_passed > before_passed
        }
        _ => false,
    }
}

fn restore_reaches(before: &str, after: &str, best: usize) -> bool {
    match (parse_score(before), parse_score(after)) {
        (Some((before_passed, before_total)), Some((after_passed, after_total))) => {
            after_total == before_total && after_passed > before_passed && after_passed >= best
        }
        _ => false,
    }
}

fn parse_score(score: &str) -> Option<(usize, usize)> {
    let (passed, total) = score.split_once('/')?;
    Some((passed.parse().ok()?, total.parse().ok()?))
}

fn best_applied_score(
    entries: &[EvolveLedgerEntry],
    repo: &str,
    baseline: &str,
    model: &str,
    total: usize,
) -> Option<usize> {
    entries
        .iter()
        .filter(|entry| {
            entry.applied
                && entry.repo == repo
                && entry.baseline == baseline
                && entry.model == model
        })
        .filter_map(|entry| entry.post_score.as_deref().and_then(parse_score))
        .filter(|(_, entry_total)| *entry_total == total)
        .map(|(passed, _)| passed)
        .max()
}

fn ledger_entries_for_rounds(
    rounds: &[EvolveRound],
    repo: &str,
    baseline: &str,
    model: &str,
    base_commit: &str,
    run_root: &str,
) -> Vec<EvolveLedgerEntry> {
    let mut entries = Vec::new();
    let mut applied_seen = false;
    for row in rounds {
        if row.applied {
            applied_seen = true;
        } else if applied_seen && row.eval_passed {
            continue;
        }
        let post_score = row
            .post_score
            .clone()
            .or_else(|| row.eval_passed.then(|| row.score.clone()));
        entries.push(EvolveLedgerEntry {
            recorded_at: agent_evolution_market::store::now_rfc3339(),
            repo: repo.to_string(),
            baseline: baseline.to_string(),
            model: model.to_string(),
            commit: row
                .commit
                .clone()
                .unwrap_or_else(|| base_commit.to_string()),
            pre_score: row.score.clone(),
            post_score,
            result: row.result.clone(),
            applied: row.applied,
            failed_task: row.failed_task.clone(),
            friction: None,
            generation: row.generation,
            tag: row.tag.clone(),
            run_root: run_root.to_string(),
        });
    }
    entries
}

fn read_ledger(path: &Path) -> Result<Vec<EvolveLedgerEntry>, String> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let body =
        fs::read_to_string(path).map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    let mut entries = Vec::new();
    for (index, line) in body.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let entry: EvolveLedgerEntry = serde_json::from_str(line).map_err(|err| {
            format!(
                "{} line {} is not a ledger entry: {err}",
                path.display(),
                index + 1
            )
        })?;
        entries.push(entry);
    }
    Ok(entries)
}

fn append_ledger(path: &Path, entry: &EvolveLedgerEntry) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
        }
    }
    let line =
        serde_json::to_string(entry).map_err(|err| format!("cannot encode ledger entry: {err}"))?;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|err| format!("cannot open {}: {err}", path.display()))?;
    writeln!(file, "{line}").map_err(|err| format!("cannot append {}: {err}", path.display()))?;
    file.sync_all()
        .map_err(|err| format!("cannot sync {}: {err}", path.display()))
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

fn run_cycle_eval(round_root: &Path, task: &str, model: &str, repo: &Path) -> EvalRun {
    let log_path = round_root.join("eval.log");
    let json_path = round_root.join("eval.json");
    // In the Agent Evolution checkout, run the source rather than whatever binary is
    // currently installed: after --apply, the next round must compile the
    // merged code, not reuse the pre-repair executable. A dedicated target
    // directory also avoids trying to replace the running agent-evolution.exe on
    // Windows.
    let mut command = Command::new("cargo");
    command.current_dir(repo);
    let shown = if repo.join("crates").join("cli").join("Cargo.toml").is_file() {
        let target = round_root
            .parent()
            .map(|path| path.join("eval-target"))
            .unwrap_or_else(|| round_root.join("eval-target"));
        command.arg("run").arg("--target-dir").arg(&target).args([
            "-q",
            "-p",
            "agent-evolution-cli",
            "--",
        ]);
        format!(
            "cargo run --target-dir {} -q -p agent-evolution-cli -- ",
            target.display()
        )
    } else {
        let Ok(exe) = std::env::current_exe() else {
            let message = "cannot locate current executable\n";
            let _ = fs::write(&log_path, message);
            return EvalRun {
                exit: EXIT_FAILURE,
                log: log_path.display().to_string(),
            };
        };
        command = Command::new(&exe);
        command.current_dir(repo);
        format!("{} ", exe.display())
    };
    command
        .arg("eval")
        .arg("--general")
        .arg("--live")
        .arg("--task")
        .arg(task)
        .arg("--brief")
        .arg(round_root)
        .arg("--keep")
        .arg("--json");
    if !model.is_empty() {
        command.arg("--model").arg(model);
    }
    let output = command.output();
    match output {
        Ok(output) => {
            let _ = fs::write(&json_path, &output.stdout);
            let log = format!(
                "$ {shown}eval --general --live --task {} --brief {} --keep --json{}\n\
                 exit: {}\n\n--- stdout ---\n{}\n--- stderr ---\n{}",
                task,
                round_root.display(),
                if model.is_empty() {
                    String::new()
                } else {
                    format!(" --model {model}")
                },
                output.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            let _ = fs::write(&log_path, log);
            EvalRun {
                exit: output.status.code().unwrap_or(EXIT_FAILURE),
                log: log_path.display().to_string(),
            }
        }
        Err(err) => {
            let message = format!("cannot run {shown}: {err}\n");
            let _ = fs::write(&log_path, &message);
            EvalRun {
                exit: EXIT_FAILURE,
                log: log_path.display().to_string(),
            }
        }
    }
}

fn latest_brief(root: &Path) -> Option<PathBuf> {
    if root.join("index.md").is_file() {
        return Some(root.to_path_buf());
    }
    let mut best: Option<(String, PathBuf)> = None;
    let entries = fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() || !path.join("index.md").is_file() {
            continue;
        }
        let Some(name) = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
        else {
            continue;
        };
        if best.as_ref().map(|(old, _)| name > *old).unwrap_or(true) {
            best = Some((name, path));
        }
    }
    best.map(|(_, path)| path)
}

fn tail_chars(text: &str, limit: usize) -> String {
    let count = text.chars().count();
    if count <= limit {
        return text.to_string();
    }
    text.chars().skip(count - limit).collect()
}

fn check_state(value: &Value) -> &'static str {
    if !value.get("ran").and_then(Value::as_bool).unwrap_or(false) {
        "SKIP"
    } else if value
        .get("passed")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        "PASS"
    } else {
        "FAIL"
    }
}

fn render_cycle(
    json: bool,
    report: &CycleReport,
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
            "self cycle: {}",
            if report.ok { "ok" } else { "FAILED" }
        );
        let _ = writeln!(stdout, "  task:    {}", report.task);
        let _ = writeln!(
            stdout,
            "  model:   {}",
            if report.model.is_empty() {
                "(configured)"
            } else {
                &report.model
            }
        );
        let _ = writeln!(
            stdout,
            "  rounds:  {} of at most {}",
            report.rounds.len(),
            report.max_rounds
        );
        let _ = writeln!(stdout, "  result:  {}", report.result);
        let _ = writeln!(stdout, "  run:     {}", report.run_root);
        if report.dry_run {
            let _ = writeln!(
                stdout,
                "  plan:    eval --general --live --task {} --keep, then self repair on a failure",
                report.task
            );
        }
        for row in &report.rounds {
            if row.eval_passed {
                let _ = writeln!(stdout, "  round {}: eval PASS", row.round);
                continue;
            }
            let _ = writeln!(
                stdout,
                "  round {}: eval FAIL (exit {})",
                row.round, row.eval_exit
            );
            if let Some(brief) = &row.brief {
                let _ = writeln!(stdout, "    brief:  {brief}");
            }
            if let Some(log) = &row.eval_log {
                let _ = writeln!(stdout, "    log:    {log}");
            }
            if let Some(exit) = row.repair_exit {
                if let Some(repair) = &row.repair {
                    let ok = repair.get("ok").and_then(Value::as_bool).unwrap_or(false);
                    let applied = repair
                        .get("applied")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let eval_state = repair.get("eval").map(check_state).unwrap_or("SKIP");
                    let verify_state = repair.get("verify").map(check_state).unwrap_or("SKIP");
                    let _ = writeln!(
                        stdout,
                        "    repair: exits={exit} ok={} applied={} eval={eval_state} verify={verify_state}",
                        if ok { "yes" } else { "no" },
                        if applied { "yes" } else { "no" }
                    );
                    if let Some(worktree) = repair.get("worktree").and_then(Value::as_str) {
                        let _ = writeln!(stdout, "    worktree: {worktree}");
                    }
                    if let Some(patch) = repair.get("patch").and_then(Value::as_str) {
                        let _ = writeln!(stdout, "    patch:  {patch}");
                    }
                } else {
                    let _ = writeln!(stdout, "    repair: exits={exit} (no JSON report)");
                }
            }
            if let Some(error) = &row.repair_error {
                let _ = writeln!(stdout, "    error:  {error}");
            }
        }
        if report.result == "proposal" {
            let _ = writeln!(
                stdout,
                "  note:    verified patch left unmerged; inspect the worktree before deciding whether to rerun with --apply"
            );
        } else if report.result == "eval-failed" {
            let _ = writeln!(
                stdout,
                "  note:    eval failed before writing a brief; no repair was attempted"
            );
        } else if report.result == "apply-failed" {
            let _ = writeln!(
                stdout,
                "  note:    --apply was requested but the repair was not merged"
            );
        }
    }
    if report.ok {
        EXIT_OK
    } else {
        EXIT_FAILURE
    }
}

fn next_card_id(worktree: &Path) -> Result<(String, usize), String> {
    let dir = worktree.join("tests").join("golden").join("general");
    let mut entries: Vec<PathBuf> = fs::read_dir(&dir)
        .map_err(|err| format!("read {}: {err}", dir.display()))?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("json"))
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .map(|name| name != "baseline.json")
                .unwrap_or(false)
        })
        .collect();
    entries.sort();
    let mut ids = BTreeSet::new();
    let mut max = 0usize;
    for path in &entries {
        let text =
            fs::read_to_string(path).map_err(|err| format!("read {}: {err}", path.display()))?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|err| format!("parse {}: {err}", path.display()))?;
        let Some(id) = value.get("id").and_then(Value::as_str) else {
            return Err(format!("{} has no id", path.display()));
        };
        ids.insert(id.to_string());
        if let Some(number) = id
            .strip_prefix('G')
            .and_then(|rest| rest.parse::<usize>().ok())
        {
            max = max.max(number);
        }
    }
    let mut next = max + 1;
    loop {
        let candidate = format!("G{next}");
        if !ids.contains(&candidate) {
            return Ok((candidate, entries.len()));
        }
        next += 1;
    }
}

fn grow_prompt(worktree: &Path, from: &str, new_id: &str, card_name: &str) -> String {
    let wanted = from.trim().to_ascii_uppercase();
    let dir = worktree.join("tests").join("golden").join("general");
    let mut source_path = None;
    let mut source_text = String::new();
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            if let Ok(text) = fs::read_to_string(&path) {
                if let Ok(value) = serde_json::from_str::<Value>(&text) {
                    if value.get("id").and_then(Value::as_str) == Some(wanted.as_str()) {
                        source_path = Some(path);
                        source_text = text;
                        break;
                    }
                }
            }
        }
    }
    let source_path = source_path
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| format!("tests/golden/general/<{wanted}>"));
    let target = format!("tests/golden/general/{card_name}");
    format!(
        "You are adding exactly one evaluation card to the Agent Evolution repository at {}.\n\
         \n\
         Read the source card at {source_path}. Its full JSON is included below so you do not need to guess the schema.\n\
         \n\
         Create exactly one new file: {target}\n\
         \n\
         Requirements:\n\
         - id must be exactly \"{new_id}\"; copy title/kind/summary style from the source.\n\
         - The new card must be HARDER than the source: keep the same capability family and add one concrete edge case the source does not test (an extra row, a second sheet, a missing file, a conflicting value, a longer chain, etc.). Do not merely rename it.\n\
         - prompt must be self-contained and exact about file names, values, commands, and the final answer.\n\
         - allowedTools must be a subset of the source's tools and only real registered tools.\n\
         - budget.steps and budget.toolCalls must be no larger than the source plus 50 percent.\n\
         - requires must stay the same as the source.\n\
         - seeds may stay empty unless the task needs an input file.\n\
         - fixture must be a correct answer that passes every non-liveOnly check. Never put a liveOnly assertion in fixture.\n\
         - checks must contain at least three checks, use only check kinds that appear in the source card, and keep a liveOnly structural check when the source has one. Change its expected values to match the new task.\n\
         - Write valid UTF-8 JSON with no comments and no trailing commas.\n\
         - Do not edit any existing card, any Rust source, Cargo files, docs, baseline, or any other file. Do not run the evaluator; the parent process will do that.\n\
         \n\
         When the file is written, reply with one short sentence and stop.\n\
         \n\
         Source card:\n\
         {source_text}\n",
        worktree.display()
    )
}

fn run_offline_card(worktree: &Path, target: &Path, task: &str, log: &Path) -> Check {
    let command = format!(
        "cargo run --target-dir {} -q -p agent-evolution-cli -- eval --general --task {task}",
        target.display()
    );
    let mut process = Command::new("cargo");
    process.args(["run", "--target-dir"]);
    process.arg(target);
    process.args([
        "-q",
        "-p",
        "agent-evolution-cli",
        "--",
        "eval",
        "--general",
        "--task",
        task,
    ]);
    process
        .current_dir(worktree)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match process.output() {
        Ok(output) => {
            let tail = tail_text(&output.stdout, &output.stderr);
            let _ = fs::write(log, combined_output(&output.stdout, &output.stderr));
            Check {
                command,
                ran: true,
                passed: output.status.success(),
                exit_code: output.status.code(),
                tail,
                log: Some(log.display().to_string()),
            }
        }
        Err(err) => Check {
            command,
            ran: true,
            passed: false,
            exit_code: None,
            tail: format!("spawn failed: {err}"),
            log: None,
        },
    }
}

fn run_eval_card_with_brief(
    worktree: &Path,
    target: &Path,
    task: &str,
    model: &str,
    brief_dir: &Path,
    log: &Path,
) -> Check {
    let command = format!(
        "cargo run --target-dir {} -q -p agent-evolution-cli -- eval --general --live --task {task} --model {model} --brief {} --keep --json",
        target.display(),
        brief_dir.display()
    );
    let mut process = Command::new("cargo");
    process.args(["run", "--target-dir"]);
    process.arg(target);
    process.args([
        "-q",
        "-p",
        "agent-evolution-cli",
        "--",
        "eval",
        "--general",
        "--live",
        "--task",
        task,
        "--model",
        model,
        "--brief",
    ]);
    process.arg(brief_dir);
    process.args(["--keep", "--json"]);
    process
        .current_dir(worktree)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match process.output() {
        Ok(output) => {
            let _ = fs::write(brief_dir.join("eval.json"), &output.stdout);
            let tail = tail_text(&output.stdout, &output.stderr);
            let _ = fs::write(log, combined_output(&output.stdout, &output.stderr));
            Check {
                command,
                ran: true,
                passed: output.status.success(),
                exit_code: output.status.code(),
                tail,
                log: Some(log.display().to_string()),
            }
        }
        Err(err) => Check {
            command,
            ran: true,
            passed: false,
            exit_code: None,
            tail: format!("spawn failed: {err}"),
            log: None,
        },
    }
}

fn run_all_eval(repo: &Path, root: &Path, model: &str, target: &Path) -> EvalRun {
    let json_path = root.join("eval.json");
    let log_path = root.join("eval.log");
    let mut process = Command::new("cargo");
    process.args(["run", "--target-dir"]);
    process.arg(target);
    process.args([
        "-q",
        "-p",
        "agent-evolution-cli",
        "--",
        "eval",
        "--general",
        "--live",
        "--history",
    ]);
    process.arg(root.join("history"));
    process.args(["--brief"]);
    process.arg(root);
    process.args(["--keep", "--json", "--model", model]);
    process
        .current_dir(repo)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match process.output() {
        Ok(output) => {
            let _ = fs::write(&json_path, &output.stdout);
            let log = format!(
                "$ agent-evolution eval --general --live (all cards)\nexit: {}\n\n--- stdout ---\n{}\n--- stderr ---\n{}",
                output.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            let _ = fs::write(&log_path, log);
            EvalRun {
                exit: output.status.code().unwrap_or(EXIT_FAILURE),
                log: log_path.display().to_string(),
            }
        }
        Err(err) => {
            let message = format!("cannot run cargo eval: {err}\n");
            let _ = fs::write(&log_path, message);
            EvalRun {
                exit: EXIT_FAILURE,
                log: log_path.display().to_string(),
            }
        }
    }
}

fn run_self_repair_child(worktree: &Path, args: &[String]) -> Result<(i32, Value, String), String> {
    let exe = std::env::current_exe().map_err(|err| format!("current executable: {err}"))?;
    let output = Command::new(exe)
        .arg("self")
        .args(args)
        .current_dir(worktree)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| format!("spawn self repair: {err}"))?;
    let exit = output.status.code().unwrap_or(-1);
    let value: Value = serde_json::from_slice(&output.stdout).unwrap_or(Value::Null);
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    if value.is_null() {
        return Err(format!(
            "self repair returned no JSON (exit {exit}): {}",
            one_line(stderr.trim())
        ));
    }
    Ok((exit, value, stderr))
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

fn codify_prompt(worktree: &Path, from: &str, name: &str) -> String {
    let wanted = from.trim().to_ascii_uppercase();
    let dir = worktree.join("tests").join("golden").join("general");
    let mut source_path = None;
    let mut source_text = String::new();
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            if let Ok(text) = fs::read_to_string(&path) {
                if let Ok(value) = serde_json::from_str::<Value>(&text) {
                    if value.get("id").and_then(Value::as_str) == Some(wanted.as_str()) {
                        source_path = Some(path);
                        source_text = text;
                        break;
                    }
                }
            }
        }
    }
    let source_path = source_path
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| format!("tests/golden/general/<{wanted}>"));
    format!(
        "You are turning one Agent Evolution evaluation card into a reusable skill at {}.\n\
         \n\
         Read the source card at {source_path}. Its full JSON is included below.\n\
         \n\
         Create exactly one file: skills/{name}/SKILL.md\n\
         \n\
         The file must start with this frontmatter shape:\n\
         ---\n\
         name: {name}\n\
         description: one sentence that says when this skill helps\n\
         ---\n\
         \n\
         Then write these four sections exactly:\n\
         ## When to use\n\
         ## Procedure\n\
         ## Verification\n\
         ## Pitfalls\n\
         \n\
         Content rules:\n\
         - The procedure must be reusable beyond this one card: name the concrete tools, commands, file names, and checks, and explain why each step exists.\n\
         - Include a short worked example drawn from the card, with the exact values.\n\
         - Verification must name the command(s) that prove the output, not just 'check the file'.\n\
         - Pitfalls must include at least two real failure modes visible in this kind of task.\n\
         - Do not invent tools, commands, flags, or capabilities. Use only what the card and Agent Evolution's documented CLI actually provide.\n\
         - Do not edit any other file, code, card, Cargo file, or baseline.\n\
         \n\
         When the file is written, reply with one short sentence and stop.\n\
         \n\
         Source card:\n\
         {source_text}\n",
        worktree.display()
    )
}

fn run_skill_install(worktree: &Path, skill_dir: &Path, root: &Path) -> Check {
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(err) => return Check::skipped("", &format!("current executable: {err}")),
    };
    let command = format!(
        "{} skill install --from {} --root {} --force --json",
        exe.display(),
        skill_dir.display(),
        root.display()
    );
    let output = Command::new(exe)
        .args(["skill", "install", "--from"])
        .arg(skill_dir)
        .arg("--root")
        .arg(root)
        .args(["--force", "--json"])
        .current_dir(worktree)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output();
    match output {
        Ok(output) => Check {
            command,
            ran: true,
            passed: output.status.success(),
            exit_code: output.status.code(),
            tail: tail_text(&output.stdout, &output.stderr),
            log: None,
        },
        Err(err) => Check {
            command,
            ran: true,
            passed: false,
            exit_code: None,
            tail: format!("spawn failed: {err}"),
            log: None,
        },
    }
}

fn copy_dir(source: &Path, target: &Path) -> Result<(), String> {
    fs::create_dir_all(target).map_err(|err| format!("create {}: {err}", target.display()))?;
    for entry in fs::read_dir(source).map_err(|err| format!("read {}: {err}", source.display()))? {
        let entry = entry.map_err(|err| format!("read entry: {err}"))?;
        let from = entry.path();
        let to = target.join(entry.file_name());
        if from.is_dir() {
            copy_dir(&from, &to)?;
        } else {
            fs::copy(&from, &to)
                .map_err(|err| format!("copy {} to {}: {err}", from.display(), to.display()))?;
        }
    }
    Ok(())
}

fn prepare_skill_home(home: &Path, skill_dir: &Path, name: &str) -> Result<PathBuf, String> {
    fs::create_dir_all(home).map_err(|err| format!("create {}: {err}", home.display()))?;
    let config_path =
        agent_evolution_config::default_path().map_err(|err| err.message().to_string())?;
    let config_text = fs::read_to_string(&config_path)
        .map_err(|err| format!("read {}: {err}", config_path.display()))?;
    let mut config: Value = serde_json::from_str(&config_text)
        .map_err(|err| format!("parse {}: {err}", config_path.display()))?;
    let skills_root = home.join("skills");
    fs::create_dir_all(&skills_root)
        .map_err(|err| format!("create {}: {err}", skills_root.display()))?;
    copy_dir(skill_dir, &skills_root.join(name))?;
    let object = config
        .as_object_mut()
        .ok_or_else(|| "config is not a JSON object".to_string())?;
    let skills = object
        .entry("skills".to_string())
        .or_insert_with(|| serde_json::json!({}));
    if !skills.is_object() {
        *skills = serde_json::json!({});
    }
    skills["roots"] = serde_json::json!([skills_root.to_string_lossy()]);
    let body =
        serde_json::to_string_pretty(&config).map_err(|err| format!("encode config: {err}"))?;
    fs::write(home.join("config.json"), body).map_err(|err| format!("write config: {err}"))?;
    if let Some(source_home) = config_path.parent() {
        for file in ["token", "auth.json", "credentials.json"] {
            let from = source_home.join(file);
            if from.is_file() {
                let _ = fs::copy(&from, home.join(file));
            }
        }
    }
    Ok(home.to_path_buf())
}

fn run_eval_card_with_home(
    worktree: &Path,
    target: &Path,
    task: &str,
    model: &str,
    home: &Path,
    log: &Path,
) -> Check {
    let command = format!(
        "AGENT_EVOLUTION_HOME={} cargo run --target-dir {} -q -p agent-evolution-cli -- eval --general --live --task {task} --model {model} --json",
        home.display(),
        target.display()
    );
    let mut process = Command::new("cargo");
    process
        .args(["run", "--target-dir"])
        .arg(target)
        .args([
            "-q",
            "-p",
            "agent-evolution-cli",
            "--",
            "eval",
            "--general",
            "--live",
            "--task",
            task,
            "--model",
            model,
            "--json",
        ])
        .current_dir(worktree)
        .env("AGENT_EVOLUTION_HOME", home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match process.output() {
        Ok(output) => {
            let tail = tail_text(&output.stdout, &output.stderr);
            let _ = fs::write(log, combined_output(&output.stdout, &output.stderr));
            Check {
                command,
                ran: true,
                passed: output.status.success(),
                exit_code: output.status.code(),
                tail,
                log: Some(log.display().to_string()),
            }
        }
        Err(err) => Check {
            command,
            ran: true,
            passed: false,
            exit_code: None,
            tail: format!("spawn failed: {err}"),
            log: None,
        },
    }
}

fn render_codify(
    json: bool,
    report: &CodifyReport,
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
        "self skill: {}",
        if report.ok { "ok" } else { "FAILED" }
    );
    let _ = writeln!(stdout, "  result:   {}", report.result);
    let _ = writeln!(stdout, "  card:     {}", report.from_card);
    let _ = writeln!(stdout, "  skill:    {}", report.name);
    let _ = writeln!(stdout, "  repo:     {}", report.repo);
    let _ = writeln!(stdout, "  worktree: {}", report.worktree);
    let _ = writeln!(stdout, "  run:      {}", report.run_root);
    let _ = writeln!(
        stdout,
        "  author:   exit {} in {} steps: {}",
        report.agent_exit, report.steps, report.agent_reason
    );
    render_check(stdout, "install", &report.install);
    render_check(stdout, "verify", &report.verify);
    if let Some(check) = &report.smoke {
        render_check(stdout, "smoke", check);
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
            "agent-evolution self: skill failed: {}",
            report.result
        );
        EXIT_FAILURE
    } else {
        EXIT_OK
    }
}
