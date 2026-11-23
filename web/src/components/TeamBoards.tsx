// The team-board view: what `hearth team run` left on this machine, as one list.
//
// Three things this pane refuses to do, because the API refuses to know them:
//
//   * It does not call an unfinished worker a failure. `ok: null` is its own
//     state ("unknown") with its own class, because a board read mid-run must not
//     make every worker look broken.
//   * It does not print a parallelism number. `parallel` is always `null` in this
//     build — nothing persists it — so the cell says unknown rather than a
//     plausible default.
//   * It does not derive a percentage, a progress bar or a "time ago" from data
//     that is not there. Counts come from the rows the server sent; nothing else
//     is computed.
//
// It is also read-only and cheap: `load` is one GET, the detail of a board is the
// data already in hand, and expanding a board starts no request.
import { Fragment, useEffect, useId, useRef, useState } from 'react';
import { ApiError } from '../api/client';
import {
  parseBoards,
  taskStatusCounts,
  workerState,
  workerStateCounts,
  type TaskStatusCount,
  type TeamBoard,
  type TeamBoardReport,
  type TeamTask,
  type TeamWorker,
  type WorkerState,
} from '../api/teams';
import { t as ui } from '../i18n';


export interface TeamBoardsProps {
  /**
   * Reads `GET /api/teams` (or the unwrapped `GET /api/teams/{board}`) straight
   * from the client. The component owns the request so the failure state is
   * always the one the contract describes: the error code, plus where the CLI
   * can still answer. It may return the decoded report or the raw body —
   * `parseBoards` accepts either.
   *
   * Pass a stable function (`useCallback`) or a module-level one; a new
   * identity each render is tolerated (it is held in a ref), but the pane then
   * will not re-read when you meant it to.
   */
  load: () => Promise<unknown>;
}

/** The three states, with the evidence each one stands on. */
const STATE_TEXT: Record<WorkerState, { label: string; hint: string }> = {
  finished: {
    label: 'row.terminal.ok',
    hint: 'dyn.af1cfdd04f',
  },
  failed: {
    label: 'row.failed',
    hint: 'dyn.591a4d6efa',
  },
  unknown: {
    label: 'ui.d9c32a4c3d',
    hint: 'dyn.172a89e064',
  },
};

/** A class-name-safe slug for a status this build may never have seen. */
function statusClass(status: string): string {
  const slug = status.replace(/[^A-Za-z0-9_-]+/g, '-').replace(/^-+|-+$/g, '');
  return slug === '' ? 'none' : slug.toLowerCase();
}

function statusLabel(status: string): string {
  return status === '' ? ui("dyn.3aa9c9a305") : status;
}

/** `n task(s)`, so a count of one does not read as a plural. */
function plural(count: number, one: string, many: string): string {
  return `${String(count)} ${count === 1 ? one : many}`;
}

function describeError(cause: unknown): string {
  // The envelope's code is the stable half; the message is for the operator.
  if (cause instanceof ApiError) return `${cause.code}: ${cause.message}`;
  return cause instanceof Error ? cause.message : String(cause);
}

function TaskCounts({ counts, total }: { counts: readonly TaskStatusCount[]; total: number }) {
  if (total === 0) {
    return (
      <p className="team-board-tasks team-board-tasks-empty">{ui('ui.f274bf1fbb')}<code>board.json</code>{ui('ui.d3add5adeb')}</p>
    );
  }
  return (
    <p className="team-board-tasks">{ui('ui.3172b317f9')}<span className="team-board-total">{String(total)}</span>
      <span className="muted"> — </span>
      {counts.map((entry, index) => (
        <Fragment key={`${entry.status}:${String(index)}`}>
          {index === 0 ? null : <span className="muted"> · </span>}
          <span className={`team-task-count team-task-count-${statusClass(entry.status)}`}>
            {statusLabel(entry.status)} {String(entry.count)}
          </span>
        </Fragment>
      ))}
    </p>
  );
}

function StateCounts({ workers }: { workers: readonly TeamWorker[] }) {
  const counts = workerStateCounts(workers);
  const states: readonly WorkerState[] = ['finished', 'failed', 'unknown'];
  return (
    <p className="team-board-workers">{ui('ui.40531bf0a9')}<span className="team-board-total">{String(workers.length)}</span>
      <span className="muted"> — </span>
      {states.map((state, index) => (
        <Fragment key={state}>
          {index === 0 ? null : <span className="muted"> · </span>}
          <span className={`team-worker-count team-worker-count-${state}`}>
            {ui(STATE_TEXT[state].label)} {String(counts[state])}
          </span>
        </Fragment>
      ))}
    </p>
  );
}

function TaskTable({ tasks }: { tasks: readonly TeamTask[] }) {
  if (tasks.length === 0) {
    return <p className="muted team-board-note">{ui('ui.4ae2a51314')}</p>;
  }
  return (
    <table className="team-board-table">
      <thead>
        <tr>
          <th scope="col">{ui('ui.3537d5ef90')}</th>
          <th scope="col">{ui('ui.3172b317f9')}</th>
          <th scope="col">{ui('ui.62e951a692')}</th>
          <th scope="col">{ui('ui.974d383f36')}</th>
        </tr>
      </thead>
      <tbody>
        {tasks.map((task, index) => (
          <tr key={`${task.id}:${String(index)}`}>
            <td className="mono">{task.id === '' ? '—' : task.id}</td>
            <td>{task.subject === '' ? <span className="muted">{ui('ui.5ad970235a')}</span> : task.subject}</td>
            <td
              className={`team-task-status team-task-status-${statusClass(task.status)}`}
              title={statusLabel(task.status)}
            >
              {statusLabel(task.status)}
            </td>
            <td className="team-task-owner">
              {task.owner === null ? (
                <span className="muted">{ui('ui.3bb92e6efc')}</span>
              ) : (
                <span className="mono">{task.owner}</span>
              )}
            </td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

function WorkerTable({ workers }: { workers: readonly TeamWorker[] }) {
  if (workers.length === 0) {
    return <p className="muted team-board-note">{ui('ui.5a064e38b6')}</p>;
  }
  return (
    <table className="team-board-table">
      <thead>
        <tr>
          <th scope="col">{ui('ui.40531bf0a9')}</th>
          <th scope="col">{ui('ui.62e951a692')}</th>
          <th scope="col">{ui('ui.64af0fd0ca')}</th>
          <th scope="col">{ui('ui.e0361480e3')}</th>
        </tr>
      </thead>
      <tbody>
        {workers.map((worker) => {
          const state = workerState(worker);
          return (
            <tr key={worker.name}>
              <td className="mono">{worker.name}</td>
              <td>
                {/* Three states, three classes: `unknown` is not a muted
                    failure, it is the absence of an answer, and the pill says
                    why in its title instead of guessing. */}
                <span
                  className={`pill team-worker-state team-worker-state-${state}`}
                  title={ui(STATE_TEXT[state].hint)}
                >
                  {ui(STATE_TEXT[state].label)}
                </span>
              </td>
              <td className="mono team-worker-events">
                {worker.events === null ? (
                  <span className="muted">{ui('ui.32833c73bd')}</span>
                ) : (
                  String(worker.events)
                )}
              </td>
              <td className="team-worker-note">
                {worker.note === '' ? (
                  <span className="muted">
                    {state === 'unknown' ? ui("dyn.28f655cc6b") : ui("dyn.4823293f83")}
                  </span>
                ) : (
                  worker.note
                )}
              </td>
            </tr>
          );
        })}
      </tbody>
    </table>
  );
}

function BoardItem({
  board,
  open,
  onToggle,
}: {
  board: TeamBoard;
  open: boolean;
  onToggle: (board: string) => void;
}) {
  // The detail region needs an id `aria-controls` can name. `useId` gives one
  // that is unique per board and safe for a directory name that may contain
  // characters an id could not.
  const detailId = useId();
  const counts = taskStatusCounts(board.tasks);
  const parallel =
    board.parallel === null ? (
      <span className="team-board-parallel team-board-parallel-unknown" title={ui('ui.edaebf2ded')}>{ui('ui.d9c32a4c3d')}</span>
    ) : (
      <span className="team-board-parallel mono">{String(board.parallel)}</span>
    );

  return (
    <li className="team-board">
      <div className="team-board-summary">
        <h3 className="team-board-title">
          <span className="mono team-board-team">
            {board.team === '' ? ui("dyn.b9bb29dde1") : board.team}
          </span>{' '}
          <span className="muted team-board-id">{board.board}</span>
        </h3>
        <p className="team-board-meta">{ui('ui.849bb8bd8e')}{' '}
          {board.createdAt === null ? (
            <span className="muted team-board-when">{ui('ui.6478dde454')}</span>
          ) : (
            // The server stamps UTC and says so; the raw string is shown rather
            // than a localised one, because a board's clock is the server's.
            <time className="mono team-board-when" dateTime={board.createdAt}>
              {board.createdAt}
            </time>
          )}
          <span className="muted"> · </span>{ui('ui.bc2cf92d02')}{parallel}
        </p>
        <TaskCounts counts={counts} total={board.tasks.length} />
        <StateCounts workers={board.workers} />
        {board.diagnostics.length > 0 && (
          <p className="team-board-diagnostic-badge">
            <span className="pill pill-warn" title={ui('ui.13b5d95051')}>
              {plural(board.diagnostics.length, ui("dyn.a7ab191393"), ui("dyn.a7ab191393"))}
            </span>
          </p>
        )}
        <button
          type="button"
          className="button team-board-toggle"
          aria-expanded={open}
          aria-controls={detailId}
          aria-label={ui("dyn.6ac6c52ae4", { v1: open ? ui('common.hide') : ui('common.show'), v2: board.board })}
          onClick={() => {
            onToggle(board.board);
          }}
        >
          {open ? ui("dyn.8584921b6d") : ui("dyn.a674cb6988")}
        </button>
      </div>
      {open && (
        <div className="team-board-detail" id={detailId}>
          {board.diagnostics.length > 0 && (
            <>
              <h4 className="team-board-detail-head">{ui('ui.e0b4789417')}</h4>
              <ul className="team-board-diagnostics">
                {board.diagnostics.map((line, index) => (
                  <li key={`${String(index)}:${line}`}>{line}</li>
                ))}
              </ul>
            </>
          )}
          <h4 className="team-board-detail-head">{ui('ui.3172b317f9')}</h4>
          <TaskTable tasks={board.tasks} />
          <h4 className="team-board-detail-head">{ui('ui.40531bf0a9')}</h4>
          <WorkerTable workers={board.workers} />
        </div>
      )}
    </li>
  );
}

export function TeamBoards({ load }: TeamBoardsProps) {
  const [report, setReport] = useState<TeamBoardReport | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [reading, setReading] = useState(true);
  const [attempt, setAttempt] = useState(0);
  const [expanded, setExpanded] = useState<readonly string[]>([]);

  // The loader is kept in a ref so a parent that passes a fresh arrow each
  // render does not turn into a fetch loop; the effect below re-runs only on an
  // explicit retry, which is the one time a second GET is intended.
  const loadRef = useRef(load);
  useEffect(() => {
    loadRef.current = load;
  }, [load]);

  useEffect(() => {
    let live = true;
    setReading(true);
    setError(null);
    loadRef
      .current()
      .then((value: unknown) => {
        if (!live) return;
        setReport(parseBoards(value));
      })
      .catch((cause: unknown) => {
        if (!live) return;
        // The report is cleared: half a page of stale boards beside an error
        // would read as "these are current and that one failed".
        setReport(null);
        setError(describeError(cause));
      })
      .finally(() => {
        if (live) setReading(false);
      });
    return () => {
      live = false;
    };
  }, [attempt]);

  const toggle = (board: string): void => {
    setExpanded((previous) =>
      previous.includes(board)
        ? previous.filter((name) => name !== board)
        : [...previous, board],
    );
  };

  const boards = report?.boards ?? [];

  return (
    <section className="teams" aria-label={ui('ui.3d9e5b1255')}>
      <div className="teams-head">
        <h2 className="teams-title">{ui('ui.3d9e5b1255')}</h2>
        <button
          type="button"
          className="button teams-retry"
          onClick={() => {
            setAttempt((previous) => previous + 1);
          }}
          disabled={reading}
        >
          {reading && report === null ? ui("dyn.fcabadb2a7") : ui("dyn.7784972fc8")}
        </button>
      </div>
      <p className="muted teams-note">{ui('ui.f31bae8ea0')}<code>hearth team run</code>{ui('ui.dcd4550f8e')}</p>

      {reading && <p className="muted teams-note team-reading">{ui('ui.bb18bc1af4')}</p>}

      {error !== null && (
        <p className="banner banner-error" role="alert">{ui('ui.52b5931e9a')}<code>{error}</code>{ui('ui.f4a0f9b982')}{' '}
          <code>hearth team list</code>。
        </p>
      )}

      {!reading && error === null && boards.length === 0 && (
        <p className="empty teams-empty">{ui('ui.9ee3bf127f')}<code>hearth team list</code>{' '}{ui('ui.e9ea260e34')}</p>
      )}

      {boards.length > 0 && (
        <ul className="teams-list">
          {boards.map((board) => (
            <BoardItem
              key={board.board}
              board={board}
              open={expanded.includes(board.board)}
              onToggle={toggle}
            />
          ))}
        </ul>
      )}
    </section>
  );
}