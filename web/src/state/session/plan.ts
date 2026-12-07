// The plan a session is working to.
//
// `todo_write` is stateless: it writes nothing of its own. The complete list is
// in the tool call's arguments, and every call replaces the previous one. So the
// newest call that has a readable list *is* the plan; reading it from the log is
// the only way to know where a session actually is, and a later failed call must
// not erase the last plan that did land.
import type { Row, ToolRow } from '../transcript/rows';

export type PlanStatus = 'pending' | 'in_progress' | 'completed';

export interface PlanItem {
  text: string;
  status: PlanStatus;
}

export interface Plan {
  items: readonly PlanItem[];
  /** Seq of the `todo_write` call this list came from. */
  seq: number;
}

function isStatus(value: unknown): value is PlanStatus {
  return value === 'pending' || value === 'in_progress' || value === 'completed';
}

/** Decode the tool arguments into items; malformed entries are dropped, not guessed. */
export function planFromArgs(args: unknown): PlanItem[] {
  if (args === null || typeof args !== 'object') return [];
  const items = (args as Record<string, unknown>)['items'];
  if (!Array.isArray(items)) return [];
  const out: PlanItem[] = [];
  for (const raw of items) {
    if (raw === null || typeof raw !== 'object') continue;
    const record = raw as Record<string, unknown>;
    const text = record['text'];
    const status = record['status'];
    if (typeof text !== 'string' || text.trim() === '' || !isStatus(status)) continue;
    out.push({ text: text.trim(), status });
  }
  return out;
}

/**
 * The newest readable plan in the projection.
 *
 * A call that already failed is skipped: its arguments may be the request that
 * the tool rejected, and showing a rejected plan as the current one would claim
 * the agent is following steps it never accepted.
 */
export function latestPlan(rows: readonly Row[]): Plan | null {
  for (let index = rows.length - 1; index >= 0; index -= 1) {
    const row = rows[index];
    if (row === undefined || row.kind !== 'tool') continue;
    const tool = row as ToolRow;
    if (tool.tool !== 'todo_write' || tool.ok === false) continue;
    const items = planFromArgs(tool.args);
    if (items.length === 0) continue;
    return { items, seq: tool.seq };
  }
  return null;
}

/** How many items are in each state, for the panel header. */
export function planCounts(items: readonly PlanItem[]): Record<PlanStatus, number> {
  const counts: Record<PlanStatus, number> = {
    pending: 0,
    in_progress: 0,
    completed: 0,
  };
  for (const item of items) counts[item.status] += 1;
  return counts;
}
