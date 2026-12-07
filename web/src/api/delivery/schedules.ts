// `GET /api/delivery/schedules.ts`: the scheduled tasks this process can see, with each
// rule's next occurrence. The route is newer than the frozen protocol module,
// so this follows `teams` and `presents`: nothing throws, a missing member
// degrades, and one unreadable row never takes the others off the screen.
//
// Three facts are deliberately kept apart rather than flattened:
//
//   * `nextMs: null` means the rule has no further occurrence. That is a fact
//     about the rule, not a failure, and not "unknown".
//   * `runs: 0` with `lastRunMs: null` means the task has never fired.
//   * `diagnostics` are the server's own sentences. They are shown, never
//     parsed: a diagnostic is a message to a person.

/** One scheduled task, as `GET /api/delivery/schedules.ts` lists it. */
export interface ScheduleTask {
  id: string;
  /** The rrule exactly as the operator typed it. */
  rule: string;
  prompt: string;
  /** The next instant, or `null` when the rule produces no further one. */
  nextMs: number | null;
  lastRunMs: number | null;
  createdMs: number;
  startMs: number;
  runs: number;
  /** A paused task keeps its row and history but is skipped by the tick. */
  paused: boolean;
  /** A queued manual run, or `null` when none is owed. */
  runRequestedMs: number | null;
}

/** The whole answer, including the registry path an operator may need. */
export interface ScheduleReport {
  tasks: ScheduleTask[];
  /** The `tasks.json` this answer was read from. */
  path: string;
  /** Human sentences; empty on a healthy registry. */
  diagnostics: string[];
}

const EMPTY_SCHEDULES: ScheduleReport = { tasks: [], path: '', diagnostics: [] };

function asRecord(value: unknown): Record<string, unknown> | null {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function num(value: unknown): number | null {
  return typeof value === 'number' && Number.isFinite(value) ? value : null;
}

function str(value: unknown): string {
  return typeof value === 'string' ? value : '';
}

function oneTask(value: unknown): ScheduleTask | null {
  const row = asRecord(value);
  if (row === null) return null;
  const id = str(row.id);
  // Without an id there is nothing to key a row by, and two tasks on one
  // registry cannot be told apart.
  if (id === '') return null;
  return {
    id,
    rule: str(row.rule),
    prompt: str(row.prompt),
    nextMs: num(row.nextMs),
    lastRunMs: num(row.lastRunMs),
    createdMs: num(row.createdMs) ?? 0,
    startMs: num(row.startMs) ?? 0,
    runs: num(row.runs) ?? 0,
    paused: row.paused === true,
    runRequestedMs: num(row.runRequestedMs),
  };
}

/** Decode the answer without trusting its shape. Never throws. */
export function parseSchedules(value: unknown): ScheduleReport {
  const body = asRecord(value);
  if (body === null) return EMPTY_SCHEDULES;
  const tasks: ScheduleTask[] = [];
  const rawTasks = body.tasks;
  if (Array.isArray(rawTasks)) {
    for (const raw of rawTasks) {
      const task = oneTask(raw);
      if (task !== null) tasks.push(task);
    }
  }
  const diagnostics: string[] = [];
  const rawDiagnostics = body.diagnostics;
  if (Array.isArray(rawDiagnostics)) {
    for (const raw of rawDiagnostics) {
      const line = str(raw);
      if (line !== '') diagnostics.push(line);
    }
  }
  return { tasks, path: str(body.path), diagnostics };
}
