// The plan tab: the agent's own list of steps, read from `todo_write` calls.
//
// The panel does not infer progress from anything else. It shows the newest list
// the tool accepted, and says nothing when there is no list. A blank plan is a
// legitimate state, not a reason to invent an "AI is thinking" placeholder.
import type { CSSProperties } from 'react';
import type { Plan, PlanItem, PlanStatus } from '../../state/session/plan';
import { planCounts } from '../../state/session/plan';
import '../../styles/panels/plan.css';
import { t as ui } from '../../i18n';


const STATUS_WORD: Record<PlanStatus, string> = {
  pending: 'plan.status.pending',
  in_progress: 'plan.status.inProgress',
  completed: 'plan.status.completed',
};

const STATUS_MARK: Record<PlanStatus, string> = {
  pending: '○',
  in_progress: '◐',
  completed: '✓',
};

const STATUS_CLASS: Record<PlanStatus, string> = {
  pending: 'pending',
  in_progress: 'in-progress',
  completed: 'completed',
};

function Item({ item, active }: { item: PlanItem; active: boolean }) {
  return (
    <li
      className={`plan-item plan-item-${STATUS_CLASS[item.status]}`}
      {...(active ? { 'aria-current': 'step' as const } : {})}
    >
      <span className="plan-mark" aria-hidden="true">
        {STATUS_MARK[item.status]}
      </span>
      <span className="plan-text">{item.text}</span>
      <span className="plan-status">{ui(STATUS_WORD[item.status])}</span>
    </li>
  );
}

/**
 * The compact plan strip that sits above the dock body while another tab is
 * active. It is the one line of plan a reader should not have to click a tab to
 * see; the full page stays one tab away.
 *
 * It is a button because opening the page is the only action here. The count,
 * the active step and the progress bar are all repeated in the button's
 * accessible name, so the visual composition is not the only way in.
 */
export function PlanStrip({ plan, onOpen }: { plan: Plan; onOpen(): void }) {
  const counts = planCounts(plan.items);
  const done = counts.completed;
  const total = plan.items.length;
  const activeIndex = plan.items.findIndex((item) => item.status === 'in_progress');
  const pendingIndex = plan.items.findIndex((item) => item.status === 'pending');
  const focusIndex = activeIndex >= 0 ? activeIndex : pendingIndex;
  const allDone = done === total;
  const focus = focusIndex >= 0 ? plan.items[focusIndex] : null;
  const percent = total === 0 ? 0 : Math.round((done / total) * 100);
  const title = allDone ? ui('plan.allDone') : (focus?.text ?? ui('plan.recorded'));
  const meta = allDone
    ? ui('plan.stepsDone', { count: total })
    : activeIndex >= 0
      ? counts.pending > 0
        ? ui('plan.activeMore', { step: activeIndex + 1, count: counts.pending })
        : ui('plan.active', { step: activeIndex + 1 })
      : counts.pending > 1
        ? ui('plan.pendingMore', { step: focusIndex + 1, count: counts.pending - 1 })
        : ui('plan.pendingOne', { step: focusIndex + 1 });
  const shown = plan.items.slice(0, 6);
  const rest = total - shown.length;
  const label = allDone
    ? ui('plan.openAllDone', { total })
    : ui('plan.openProgress', { done, total, meta, title });

  return (
    <button
      type="button"
      className="plan-strip"
      data-testid="plan-strip"
      aria-label={label}
      onClick={onOpen}
    >
      <span className="plan-strip-count" aria-hidden="true">
        <span className="plan-strip-fraction">
          <b>{String(done)}</b>
          <span>{` / ${String(total)}`}</span>
        </span>
        <span className="plan-strip-count-label">{ui('ui.66f727137e')}</span>
      </span>
      <span className="plan-strip-rule" aria-hidden="true" />
      <span className="plan-strip-body" aria-hidden="true">
        <span className="plan-strip-title">{title}</span>
        <span className="plan-strip-meta">{meta}</span>
        <span className="plan-strip-progress">
          <span style={{ width: `${String(percent)}%` }} />
        </span>
      </span>
      <span className="plan-strip-dots" aria-hidden="true">
        {shown.map((item, index) => (
          <span
            key={`${String(index)}:${item.text}`}
            className={`plan-strip-dot plan-strip-dot-${STATUS_CLASS[item.status]}`}
          >
            {STATUS_MARK[item.status]}
          </span>
        ))}
        {rest > 0 && <span className="plan-strip-rest">{`+${String(rest)}`}</span>}
      </span>
      <span className="plan-strip-open" aria-hidden="true">
        ›
      </span>
    </button>
  );
}

export function PlanPanel({ plan }: { plan: Plan | null }) {
  if (plan === null) {
    return (
      <section className="plan-panel plan-panel-empty" data-testid="plan-panel" aria-label={ui('ui.ab387e9587')}>
        <header className="plan-head">
          <span className="plan-kicker">{ui('ui.c17bb5de3f')}</span>
        </header>
        <div className="plan-empty-body">
          <p className="plan-empty-title">{ui('ui.3aa3b5d072')}</p>
          <p>{ui('ui.59ce7b505d')}</p>
        </div>
      </section>
    );
  }

  const counts = planCounts(plan.items);
  const done = counts.completed;
  const total = plan.items.length;
  const activeIndex = plan.items.findIndex((item) => item.status === 'in_progress');
  const percent = total === 0 ? 0 : Math.round((done / total) * 100);

  return (
    <section
      className="plan-panel"
      data-testid="plan-panel"
      aria-label={ui('ui.ab387e9587')}
      style={{ '--plan-percent': String(percent) } as CSSProperties}
    >
      <header className="plan-head">
        <span className="plan-kicker">{ui('ui.c17bb5de3f')}</span>
        <span className="plan-fraction" title={ui('plan.fraction', { done, total })}>
          {String(done)} / {String(total)}
        </span>
      </header>
      <p className="plan-summary">
        {counts.in_progress > 0
          ? ui('plan.summary.active', { step: activeIndex + 1, pending: counts.pending })
          : done === total
            ? ui('plan.summary.allDone')
            : ui('plan.summary.pending', { pending: counts.pending })}
      </p>
      <div
        className="plan-progress"
        role="progressbar"
        aria-valuemin={0}
        aria-valuemax={total}
        aria-valuenow={done}
        aria-label={ui('ui.9f0279b744')}
      >
        <span style={{ width: `${String(percent)}%` }} />
      </div>
      <ol className="plan-list">
        {plan.items.map((item, index) => (
          <Item key={`${String(index)}:${item.text}`} item={item} active={item.status === 'in_progress'} />
        ))}
      </ol>
      <p className="plan-source">{ui('ui.d55312e90c')}</p>
    </section>
  );
}
