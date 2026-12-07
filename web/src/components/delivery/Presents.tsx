// The handoff pane: the files the model gave the operator with `present`.
//
// A handoff is a pointer, not a transfer -- the tool copies nothing, puts
// nothing in the conversation, and appends one line to
// `<dataDir>/presented.jsonl`. This pane is the reader that line never had.
//
// What it refuses to pretend:
//
//   * A remote handoff can be opened only when the manifest recorded the host
//     and workspace (the `remote` object) and the caller supplied a workspace
//     opener. A local absolute path is shown as text unless the caller also
//     supplied the session workspace, in which case it is converted to the
//     workspace-relative path the file routes actually accept. Without that
//     fact, inventing a relative path from an absolute one would be a guess.
//   * It cannot tell whether the file still exists. The manifest records the
//     size the file had when it was presented, and the pane labels it that way.
//   * It does not hide the fact that the list is partial. `skipped` and
//     `truncated` are shown as their own sentence, because a short list that
//     looks complete is worse than a short list that says it is short.
//
// When `loadFile` is supplied, selecting a local handoff renders its text in
// place: markdown, JSON, CSV/TSV, HTML (in an empty sandbox) or plain text. The
// workbench route stays available for binary, truncated and full-fidelity cases.
import { useEffect, useMemo, useRef, useState } from 'react';
import {
  baseName,
  formatBytes,
  formatWhen,
  openablePath,
  parseReport,
  type Present,
  type PresentReport,
} from '../../api/delivery/presents';
import type { FileText } from '../../api/workspace/workbench';
import { t as ui } from '../../i18n';
import { ArtifactPreview } from './ArtifactPreview';

export interface PresentsProps {
  /**
   * Reads `GET /api/delivery/presents.ts` from the client. The component owns the request
   * so the failure state is always the contract's: the error code, plus the
   * command that still answers. May resolve to the report or a raw body --
   * `parseReport` accepts either.
   *
   * Pass a stable function (`useCallback`) or a module-level one; a fresh arrow
   * each render is tolerated (it is held in a ref) but will not re-read.
   */
  load: () => Promise<unknown>;
  /**
   * Ask the host to open a handoff. The argument is workspace-relative when the
   * conversion succeeded, or derived from the manifest's `remote` pair.
   * Returning false means the host has no workbench to receive it, and the pane
   * says so rather than pretending the click opened something.
   */
  onOpen?: (path: string) => boolean;
  /** The session workspace, used only to turn an absolute local path into a
   * workspace-relative path. Absent means local paths stay read-only text. */
  workspace?: string;
  /** Reads one workspace-relative file for the inline preview. */
  loadFile?: (path: string) => Promise<FileText>;
}

function describeError(cause: unknown): string {
  return cause instanceof Error ? cause.message : ui('dyn.61b0382ae1');
}

function plural(count: number, one: string, many: string): string {
  return `${String(count)} ${count === 1 ? one : many}`;
}

function normalizePath(path: string): string {
  let value = path.trim();
  if (value.startsWith('\\\\?\\UNC\\')) value = `\\\\${value.slice(8)}`;
  else if (value.startsWith('\\\\?\\')) value = value.slice(4);
  return value.replace(/\\/g, '/').replace(/\/+$/, '');
}

function isAbsolute(path: string): boolean {
  return path.startsWith('/') || /^[A-Za-z]:\//.test(path);
}

/**
 * The workspace-relative spelling of a presented path, or null when the path is
 * absolute but outside the workspace (or the workspace is unknown).
 *
 * A Windows workspace is compared case-insensitively; a POSIX one is not. A
 * relative path is already what the file route takes, so it passes through.
 * This function does not decide whether the server will allow the read: the
 * server owns containment, and this only stops the browser from guessing.
 */
export function workspaceRelativePath(path: string, workspace: string | undefined): string | null {
  const target = normalizePath(path);
  if (target === '') return null;
  if (!isAbsolute(target)) return target.replace(/^\.\//, '');
  if (workspace === undefined) return null;
  const root = normalizePath(workspace);
  if (root === '') return null;
  const windows = /^[A-Za-z]:\//.test(target) || target.startsWith('//');
  const left = windows ? target.toLowerCase() : target;
  const right = windows ? root.toLowerCase() : root;
  if (left === right) return '';
  if (!left.startsWith(`${right}/`)) return null;
  return target.slice(root.length + 1);
}

function previewPathOf(handoff: Present, workspace: string | undefined): string | null {
  if (handoff.remote !== undefined) return null;
  return workspaceRelativePath(handoff.path, workspace);
}

function openPathOf(handoff: Present, workspace: string | undefined): string | null {
  const remote = openablePath(handoff);
  if (remote !== null) return remote;
  const relative = previewPathOf(handoff, workspace);
  return relative === null || relative === '' ? null : relative;
}

function presentKey(handoff: Present): string {
  return `${String(handoff.ts)}:${handoff.path}`;
}

function HandoffRow({
  handoff,
  workspace,
  selected,
  onOpen,
  onSelect,
  previewable,
}: {
  handoff: Present;
  workspace: string | undefined;
  selected: boolean;
  onOpen: ((path: string) => boolean) | undefined;
  onSelect: (() => void) | undefined;
  previewable: boolean;
}) {
  const openPath = openPathOf(handoff, workspace);
  return (
    <li className={`present-row${selected ? ' present-row-selected' : ''}`}>
      <div className="present-head">
        <span className="mono present-name" title={handoff.path}>
          {baseName(handoff.path)}
        </span>
        <span className="muted present-size" title={ui('ui.67a35a63ba')}>
          {formatBytes(handoff.size)}
        </span>
        <time className="muted mono present-when" dateTime={handoff.ts > 0 ? new Date(handoff.ts).toISOString() : undefined}>
          {formatWhen(handoff.ts)}
        </time>
        {previewable && onSelect !== undefined && (
          <button
            type="button"
            className={`button button-ghost present-select${selected ? ' present-select-on' : ''}`}
            aria-pressed={selected}
            onClick={onSelect}
          >
            {selected ? ui('正在预览') : ui('预览')}
          </button>
        )}
      </div>
      {handoff.description !== '' && <p className="present-description">{handoff.description}</p>}
      {onOpen !== undefined && openPath !== null ? (
        <button
          type="button"
          className="button button-ghost present-open"
          title={handoff.path}
          onClick={() => {
            onOpen(openPath);
          }}
        >
          {ui('ui.presents.open')}
        </button>
      ) : (
        /* Selectable rather than a link: a `file:` link is blocked by the browser
           and a `#` link would be a lie about doing something. */
        <code className="present-path" tabIndex={0}>
          {handoff.path}
        </code>
      )}
    </li>
  );
}

export function Presents({ load, onOpen, workspace, loadFile }: PresentsProps) {
  const [report, setReport] = useState<PresentReport | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [openError, setOpenError] = useState<string | null>(null);
  const [reading, setReading] = useState(true);
  const [attempt, setAttempt] = useState(0);
  const [selected, setSelected] = useState<string | null>(null);

  // Held in a ref so a parent passing a fresh arrow each render does not become
  // a fetch loop; the effect re-runs only on an explicit retry.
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
        setReport(parseReport(value));
        setSelected(null);
      })
      .catch((cause: unknown) => {
        if (!live) return;
        // Cleared, not kept: stale rows beside an error read as "these are
        // current, and that one failed".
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

  const handoffs = report?.presents ?? [];
  const open = onOpen === undefined
    ? undefined
    : (path: string): boolean => {
        setOpenError(null);
        const sent = onOpen(path);
        if (!sent) setOpenError(path);
        return sent;
      };

  const chosen = useMemo(
    () => handoffs.find((handoff) => presentKey(handoff) === selected) ?? null,
    [handoffs, selected],
  );
  const chosenPath = chosen === null ? null : previewPathOf(chosen, workspace);
  const previewReady = chosen !== null && chosenPath !== null && chosenPath !== '' && loadFile !== undefined;

  return (
    <section className="presents" aria-label={ui('ui.3973ef8efa')}>
      <div className="presents-head">
        <h2 className="presents-title">{ui('ui.3973ef8efa')}</h2>
        <button
          type="button"
          className="button presents-retry"
          onClick={() => {
            setAttempt((previous) => previous + 1);
          }}
          disabled={reading}
        >
          {reading && report === null ? ui('dyn.fcabadb2a7') : ui('dyn.7784972fc8')}
        </button>
      </div>
      <p className="muted presents-note">{ui('presents.note')}</p>

      {reading && <p className="muted presents-note presents-reading">{ui('ui.cd178d24a2')}</p>}

      {error !== null && (
        <p className="banner banner-error" role="alert">{ui('ui.fcd413c723')}<code>{error}</code>{ui('ui.28493aed3c')}</p>
      )}

      {openError !== null && (
        <p className="banner banner-error" role="alert">
          {ui('ui.presents.openFailed')}<code>{openError}</code>{ui('ui.presents.openFailedHint')}
        </p>
      )}

      {!reading && error === null && handoffs.length === 0 && (
        <div className="empty presents-empty">
          <p className="presents-empty-title">{ui('presents.emptyTitle')}</p>
          <p className="presents-empty-hint">{ui('presents.emptyHint')}</p>
        </div>
      )}

      {handoffs.length > 0 && report !== null && (
        <div className={`presents-workspace${previewReady ? ' presents-workspace-split' : ''}`}>
          <ul className="presents-list">
            {handoffs.map((handoff) => {
              const relative = previewPathOf(handoff, workspace);
              return (
                <HandoffRow
                  key={presentKey(handoff)}
                  handoff={handoff}
                  workspace={workspace}
                  selected={selected === presentKey(handoff)}
                  onOpen={open}
                  previewable={loadFile !== undefined && relative !== null && relative !== ''}
                  onSelect={() => setSelected((current) => (current === presentKey(handoff) ? null : presentKey(handoff)))}
                />
              );
            })}
          </ul>
          {previewReady && chosenPath !== null && loadFile !== undefined && (
            <ArtifactPreview
              path={chosenPath}
              loadFile={loadFile}
              {...(open === undefined ? {} : { onOpenInWorkbench: open })}
            />
          )}
          {chosen !== null && !previewReady && (
            <p className="muted presents-note">
              {chosen.remote !== undefined
                ? ui('远端交付物不在本机工作区，不能在这里预览；用工作台打开。')
                : ui('这个交付物没有可预览的工作区相对路径；用工作台打开。')}
            </p>
          )}
          {(report.skipped > 0 || report.truncated || report.note !== null) && (
            <p className="muted presents-partial">
              {report.skipped > 0 && <>{plural(report.skipped, ui('presents.lines'), ui('presents.lines'))}{ui('ui.05c9d08227')}</>}
              {report.truncated && <>{ui('ui.3c6e0a815e')}</>}
              {report.note !== null && <>{report.note} </>}{ui('ui.2507ccdd6b')}</p>
          )}
        </div>
      )}
    </section>
  );
}
