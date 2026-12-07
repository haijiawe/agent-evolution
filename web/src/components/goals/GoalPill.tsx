// The goal chip: what this session is working toward, and how much budget is
// left, in the space a header has.
//
// It is a pure view on purpose. The route that answers `GET
// /api/sessions/{id}/goal` is newer than the frozen protocol module, so the
// fetch lives with the other fetches and this file owns only the two decisions
// a chip can get wrong:
//
//   * no goal is not an empty chip. `{"goal": null}` is a fact about the
//     session, and a blank chip in a header reads as a loading skeleton that
//     never finished.
//   * a round is promised only when the server promised it. `nextRound` is
//     absent when the budget is spent, so nothing here derives a round from
//     `rounds` to fill the gap.
import { currentRound, describeGoal, goalStatusLabel, type Goal } from '../../api/delivery/goal';
import { t as tx } from '../../i18n';


export interface GoalPillProps {
  /** The decoded goal; `null` when this session pursues none. */
  goal: Goal | null;
  /** Why the goal could not be read, when it could not. */
  error?: string | null;
  /**
   * Show the goal text inside the chip. The task bar already prints that text
   * as its headline, so it passes false and keeps only the status + budget.
   * Defaults to true so every existing header keeps its full label.
   */
  showText?: boolean;
}

export function GoalPill({ goal, error = null, showText = true }: GoalPillProps) {
  if (error !== null) {
    // The error replaces the chip rather than sitting next to it: a cached or
    // stale goal rendered beside "could not be read" invites the reader to
    // trust a number this render could not confirm.
    return (
      <span className="goal-error" data-testid="goal-error">
        {tx("dyn.db04998272", { v1: error })}
      </span>
    );
  }
  if (goal === null) return null;
  const label = describeGoal(goal);
  return (
    <span
      className={`goal-pill goal-pill-${goal.status}`}
      data-testid="goal-pill"
      title={label}
      aria-label={label}
    >
      <span className="goal-pill-status">{goalStatusLabel(goal.status)}</span>
      <span className="goal-pill-round">
        {tx("dyn.43f7f8cc90", { v1: String(currentRound(goal)), v2: String(goal.maxRounds) })}
      </span>
      {/* The text stays a text node so the chip is still labelled when the
          stylesheet truncates it; colour alone is not a label. */}
      {showText && <span className="goal-pill-text">{goal.text}</span>}
    </span>
  );
}