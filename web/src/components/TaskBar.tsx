// The task bar is the one line a reader needs before the transcript: what is
// being worked on, what the agent is doing now, and what can be inspected next.
//
// It is deliberately not a dashboard. Every number here comes from the log
// projection that already exists (goal, todo_write, turn writes); nothing is
// invented for the layout. The bar only promotes those facts out of the small
// metadata line and into the place a person looks first.
import type { Goal } from '../api/goal';
import { fileUnit, t as ui } from '../i18n';
import { planCounts, type Plan } from '../state/plan';
import { GoalPill } from './GoalPill';

export type TaskTone = 'good' | 'busy' | 'wait' | 'muted' | 'bad';

export interface TaskBarProps {
  /** Session title, used when the session has no goal yet. */
  title: string;
  goal: Goal | null;
  goalError?: string | null;
  /** Raw session status, so activity copy can distinguish running from idle. */
  status: string;
  /** The last `turn/end` reason: idle alone cannot tell a fresh log from a failed turn. */
  lastTurnReason?: string | null;
  tone: TaskTone;
  plan: Plan | null;
  changedFiles: number;
  addedLines: number;
  removedLines: number;
  /** Human-readable workspace label, not the raw `\\?\D:\...` path. */
  workspace: string;
  /** Full path for the tooltip, when there is one. */
  workspacePath?: string;
  /** Non-null when older blocks have been compressed out of the transcript. */
  blocksLabel?: string | null;
  /** Tooltip for the block chip, naming the block ids for correlation. */
  blocksTitle?: string | null;
  rightOpen: boolean;
  rightAvailable: boolean;
  onOpenPlan: () => void;
  /** Only present when the workbench slot can actually show a per-turn diff. */
  onOpenChanges?: (() => void) | undefined;
  onToggleRight: () => void;
}

function activeStep(plan: Plan | null): string | null {
  if (plan === null) return null;
  const item = plan.items.find((entry) => entry.status === 'in_progress');
  return item === undefined ? null : item.text;
}

function activityText(
  status: string,
  plan: Plan | null,
  changedFiles: number,
  lastTurnReason: string | null,
): string {
  if (status === 'awaiting_approval') return ui('task.activity.wait');
  if (status === 'running') {
    const step = activeStep(plan);
    return step === null ? ui('task.activity.running') : ui('task.activity.step', { step });
  }
  if (status === 'ended' || status === 'aborted') return ui('task.activity.ended');
  // `turn/end` returns the stream to idle, so idle is not enough: a failed or
  // stopped turn must not read as "ready to start" while its error row sits
  // in the transcript. A completed turn with an unfinished plan is not "done"
  // either: the plan is the agent's own claim about what remains.
  if (lastTurnReason === 'error') return ui('task.activity.failed');
  if (lastTurnReason === 'cancelled') return ui('task.activity.stopped');
  if (lastTurnReason === 'completed') {
    if (plan !== null && !plan.items.every((item) => item.status === 'completed')) {
      return ui('task.activity.planOpen');
    }
    if (changedFiles > 0) return ui('task.activity.done');
    return ui('task.activity.completed');
  }
  if (changedFiles > 0) return ui('task.activity.done');
  if (plan !== null && plan.items.every((item) => item.status === 'completed')) {
    return ui('plan.allDone');
  }
  return ui('task.activity.ready');
}

/**
 * The task bar.
 *
 * Layout order matters: task text first, state second, evidence third, action
 * last. At 400px the action drops below the text rather than squeezing the goal
 * into an ellipsis nobody can read.
 */
export function TaskBar({
  title,
  goal,
  goalError = null,
  status,
  lastTurnReason = null,
  tone,
  plan,
  changedFiles,
  addedLines,
  removedLines,
  workspace,
  workspacePath,
  blocksLabel = null,
  blocksTitle = null,
  rightOpen,
  rightAvailable,
  onOpenPlan,
  onOpenChanges,
  onToggleRight,
}: TaskBarProps) {
  const goalText = goal?.text.trim() ?? '';
  // No goal is a fact, not a reason to print the session title twice. The
  // header already carries the title; this line carries the work.
  const headline = goalText === '' ? ui('task.noGoal') : goalText;
  const counts = plan === null ? null : planCounts(plan.items);
  const done = counts === null ? 0 : counts.completed;
  const total = plan === null ? 0 : plan.items.length;
  const hasFacts = plan !== null || changedFiles > 0 || (blocksLabel !== null && blocksLabel !== '');

  // A plan action that cannot reveal a plan is worse than no action. The plan
  // lives in the dock, which is a column on a wide window and a slide-over on a
  // narrow one; both can reveal it, so the button no longer disappears below
  // the three-column breakpoint.
  const action =
    changedFiles > 0 && onOpenChanges !== undefined
      ? { label: ui('task.openChanges'), run: onOpenChanges }
      : plan !== null && rightAvailable
        ? { label: ui('task.openPlan'), run: onOpenPlan }
        : rightAvailable && !rightOpen
          ? { label: ui('task.expand'), run: onToggleRight }
          : null;

  const planContent = plan === null ? null : (
    <>
      <span className="task-bar-fact-label">{ui('task.plan')}</span>
      <span className="task-bar-fact-number">
        {String(done)}/{String(total)}
      </span>
      <span className="task-mini-rail" aria-hidden="true">
        {plan.items.map((item, index) => (
          <span
            key={`${String(plan.seq)}-${String(index)}`}
            className={`task-mini-seg task-mini-seg-${item.status}`}
          />
        ))}
      </span>
    </>
  );

  return (
    <section className="task-bar" data-testid="task-bar" data-has-facts={hasFacts} data-has-action={action !== null} aria-label={ui('task.kicker')}>
      <div className="task-bar-main">
        <span className="task-bar-kicker">{ui('task.kicker')}</span>
        <h2 className="task-bar-title" title={goalText === '' ? title : goalText}>
          {headline}
        </h2>
        <div className="task-bar-meta">
          <span className={`task-bar-state task-bar-state-${tone}`} data-testid="task-bar-state">
            <span className="task-bar-dot" aria-hidden="true" />
            <span className="task-bar-activity">{activityText(status, plan, changedFiles, lastTurnReason)}</span>
          </span>
          {workspace !== '' && (
            <span className="task-bar-workspace" title={workspacePath ?? workspace}>
              {workspace}
            </span>
          )}
          <GoalPill goal={goal} error={goalError} showText={false} />
        </div>
      </div>

      {hasFacts && (
        <div className="task-bar-facts">
          {plan !== null && <span className="task-bar-fact">{planContent}</span>}

          {changedFiles > 0 ? (
            <span className="task-bar-fact">
              <span className="task-bar-fact-label">{ui('ui.3d32e0a3a6')}</span>
              <b>{String(changedFiles)}</b>
              {fileUnit(changedFiles)}
              <span className="task-bar-add">{`+${String(addedLines)}`}</span>
              <span className="task-bar-del">{`−${String(removedLines)}`}</span>
            </span>
          ) : plan === null ? null : (
            <span className="task-bar-fact task-bar-fact-quiet">{ui('task.noChanges')}</span>
          )}

          {blocksLabel !== null && blocksLabel !== '' && (
            <span
              className="task-bar-fact task-bar-fact-quiet session-compressed"
              title={blocksTitle ?? undefined}
            >
              {blocksLabel}
            </span>
          )}
        </div>
      )}

      {action !== null && (
        <div className="task-bar-action-slot">
          <button type="button" className="button task-bar-action" onClick={action.run}>
            {action.label}
          </button>
        </div>
      )}
    </section>
  );
}
