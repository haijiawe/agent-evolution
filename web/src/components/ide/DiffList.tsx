// The diff list: the centre pane's second mode, switched on from the toolbar.
//
// The contract makes `files: []` mean two different things — not a git
// repository, or a clean tree — and it does not say which. So the empty state
// names both possibilities instead of picking one: a sentence that claims
// "no changes" when there is no repository at all would be a lie the reader
// cannot check.
//
// A row is two targets, not one. Clicking the path opens the file — "I want to
// edit this" — and clicking the caret expands the lines below it, in place, so a
// reader can judge a change without losing the list. Both gestures are on the
// row because a reviewer who has to leave the list to see a hunk stops reviewing
// the list.
import { useState } from 'react';
import type { ReactElement } from 'react';
import type { DiffEntry, FileDiff } from '../../api/workspace/workbench';
import type { FileDiffState } from '../../state/workspace/workbench';
import { sideBySide } from '../../state/workspace/diff';
import { fileUnit, t as ui } from '../../i18n';


export interface DiffListProps {
  files: readonly DiffEntry[] | null;
  loading: boolean;
  error: string | null;
  /** The row whose lines are showing, if any. */
  fileDiff: FileDiffState | null;
  onOpenFile: (path: string) => void;
  onRetry: () => void;
  onToggleLines: (path: string) => void;
  onHideLines: () => void;
  onRetryLines: (path: string) => void;
  /**
   * Put this file back to its committed bytes.
   *
   * It lives inside the expanded rows rather than on the row itself: a button
   * that writes to the disk must not sit next to the button that opens a file
   * for editing, or the two get clicked by the same gesture at the same speed.
   */
  onRevert: (path: string) => void;
  /** The row whose restore is in flight, if any. */
  revertingPath: string | null;
  /** Why the last restore was refused, shown under the row it was about. */
  revertError: string | null;
}

/**
 * Colour one line of a unified diff by its first character.
 *
 * The text is git's own and is not parsed into hunks: the first character is the
 * only part of the format this renderer needs, and everything else — line
 * numbers, hunk headers, rename metadata — is shown as git wrote it. Rebuilding
 * the format would mean owning its awkward cases instead of reading them.
 */
function lineClass(line: string): string {
  // 判据必须带那个空格：git 的文件头是 "+++ b/path" / "--- a/path"，而删除行
  // 的前缀本身就是一个 '-'，内容再以 "++" 开头时整行是 "+++..."——不带空格会把
  // 内容行当成文件头，画成灰色元信息。同样的判据见 deer-flow
  // frontend/src/core/workspace-changes/summary.ts:30（它的注释也是这么写的）。
  if (line.startsWith('+++ ') || line.startsWith('--- ')) return 'wb-diff-line wb-diff-meta';
  if (line.startsWith('@@')) return 'wb-diff-line wb-diff-hunk';
  if (line.startsWith('+')) return 'wb-diff-line wb-diff-add';
  if (line.startsWith('-')) return 'wb-diff-line wb-diff-del';
  if (line.startsWith('diff ') || line.startsWith('index ') || line.startsWith('Binary ')) {
    return 'wb-diff-line wb-diff-meta';
  }
  return 'wb-diff-line';
}

function DiffText({ body }: { body: FileDiff }): ReactElement {
  // A trailing newline is not an empty last line; splitting without this drops
  // nothing but would add one.
  const lines = body.text === '' ? [] : body.text.replace(/\n$/, '').split('\n');
  if (lines.length === 0) {
    return (
      <p className="wb-empty">
        {body.status === 'unchanged'
          ? ui("dyn.83d2f609a6")
          : ui("dyn.448ed23528")}
      </p>
    );
  }
  return (
    <div className="wb-diff-body">
      <pre className="wb-diff-text">
        {lines.map((line, index) => (
          // The index is the key: two identical lines are normal in a diff and a
          // content key would collapse them into one row.
          <span key={index} className={lineClass(line)}>
            {line === '' ? '\u00a0' : line}
            {'\n'}
          </span>
        ))}
      </pre>
      {body.truncated && (
        <p className="wb-muted wb-diff-note">{ui('ui.31226852dc')}</p>
      )}
    </div>
  );
}

/**
 * 同一段改动摆成左右两列。
 *
 * 对齐由 `state/workspace/diff.ts` 决定，这里只负责画：左列是磁盘上现在的样子，右列是
 * 提交里的样子。留白的格子是真的没有对应行——一行被拆成两行时，并排视图本来
 * 就没有正确答案，假装有比承认没有更糟。
 */
function SideText({ body }: { body: FileDiff }): ReactElement {
  const rows = sideBySide(body.text);
  if (rows.length === 0) {
    return (
      <p className="wb-empty">
        {body.status === 'unchanged'
          ? ui("dyn.83d2f609a6")
          : ui("dyn.448ed23528")}
      </p>
    );
  }
  return (
    <div className="wb-diff-body">
      <table className="wb-side">
        <tbody>
          {rows.map((row, index) => {
            if (row.right === null) {
              return (
                <tr key={index} className="wb-side-wide">
                  <td colSpan={4} className={`wb-side-${row.left.kind}`}>
                    {row.left.text === '' ? '\u00a0' : row.left.text}
                  </td>
                </tr>
              );
            }
            return (
              <tr key={index}>
                <td className="wb-side-no">{row.left.no ?? ''}</td>
                <td className={`wb-side-${row.left.kind}`}>
                  {row.left.kind === 'blank' ? '\u00a0' : row.left.text === '' ? '\u00a0' : row.left.text}
                </td>
                <td className="wb-side-no">{row.right.no ?? ''}</td>
                <td className={`wb-side-${row.right.kind}`}>
                  {row.right.kind === 'blank' ? '\u00a0' : row.right.text === '' ? '\u00a0' : row.right.text}
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
      {body.truncated && (
        <p className="wb-muted wb-diff-note">{ui('ui.31226852dc')}</p>
      )}
    </div>
  );
}

export function DiffList({
  files,
  loading,
  error,
  fileDiff,
  onOpenFile,
  onRetry,
  onToggleLines,
  onHideLines,
  onRetryLines,
  onRevert,
  revertingPath,
  revertError,
}: DiffListProps) {
  // 视图形态是**读者**的偏好，不是会话的状态：它不该进事件日志，也不该在刷新后
  // 假装自己记得。放在组件里，切换一次文件树重建就回到统一格式，这是刻意的。
  const [side, setSide] = useState(false);
  return (
    <div className="wb-diff">
      <div className="wb-diff-head">
        <span>{ui('ui.a1ff8da47d')}</span>
        {files !== null && <span className="wb-muted">{files.length}{fileUnit(files.length)}</span>}
      </div>
      {loading && <p className="wb-empty">{ui('ui.b51e53042d')}</p>}
      {error !== null && (
        <div className="wb-empty wb-error">
          <p>{error}</p>
          <button type="button" className="button button-ghost" onClick={onRetry}>{ui('ui.e2d53a6d3a')}</button>
        </div>
      )}
      {!loading && error === null && files === null && (
        <p className="wb-empty">{ui('ui.35a4984644')}</p>
      )}
      {!loading && error === null && files !== null && files.length === 0 && (
        <p className="wb-empty">{ui('ui.846b97429f')}</p>
      )}
      {!loading && error === null && files !== null && files.length > 0 && (
        <ul className="wb-diff-list">
          {files.map((entry) => {
            const expanded = fileDiff !== null && fileDiff.path === entry.path;
            return (
              <li key={entry.path} className={expanded ? 'wb-diff-item wb-diff-item-open' : 'wb-diff-item'}>
                <div className="wb-diff-row-line">
                  <button
                    type="button"
                    className="wb-diff-toggle"
                    aria-expanded={expanded}
                    aria-label={expanded ? ui("dyn.f90b46834d", { v1: entry.path }) : ui("dyn.351f4690a7", { v1: entry.path })}
                    title={expanded ? ui("dyn.a7c92a92a4") : ui("dyn.695737f01e")}
                    onClick={() => {
                      onToggleLines(entry.path);
                    }}
                  >
                    {expanded ? '▾' : '▸'}
                  </button>
                  <button
                    type="button"
                    className="wb-diff-row"
                    title={ui("dyn.5b7f3e8914", { v1: entry.path })}
                    onClick={() => {
                      onOpenFile(entry.path);
                    }}
                  >
                    <span className="wb-diff-status">{entry.status}</span>
                    <span className="wb-diff-path">{entry.path}</span>
                    <span className="wb-diff-counts">
                      <span className="wb-good">+{entry.additions}</span>{' '}
                      <span className="wb-bad">-{entry.deletions}</span>
                    </span>
                  </button>
                </div>
                {expanded && fileDiff !== null && (
                  <div className="wb-diff-expand">
                    {fileDiff.loading && <p className="wb-empty">{ui('ui.62e5156191')}{entry.path}{ui('ui.4e05542d79')}</p>}
                    {!fileDiff.loading && fileDiff.error !== null && (
                      <div className="wb-empty wb-error">
                        <p>{fileDiff.error}</p>
                        <button
                          type="button"
                          className="button button-ghost"
                          onClick={() => {
                            onRetryLines(entry.path);
                          }}
                        >{ui('ui.e2d53a6d3a')}</button>
                        <button type="button" className="button button-ghost" onClick={onHideLines}>{ui('ui.5d5815647c')}</button>
                      </div>
                    )}
                    {!fileDiff.loading && fileDiff.error === null && fileDiff.body !== null && (
                      <>
                        {side ? <SideText body={fileDiff.body} /> : <DiffText body={fileDiff.body} />}
                        <div className="wb-diff-actions">
                          <button
                            type="button"
                            className="button button-ghost"
                            aria-pressed={side}
                            title={ui('ui.5f96e53458')}
                            onClick={() => {
                              setSide((on) => !on);
                            }}
                          >
                            {side ? ui("dyn.bdf98f599c") : ui("dyn.e4fc6a7a5d")}
                          </button>
                          <button
                            type="button"
                            className="button button-ghost"
                            disabled={revertingPath === entry.path}
                            title={ui('ui.f7331a3238')}
                            onClick={() => {
                              onRevert(entry.path);
                            }}
                          >
                            {revertingPath === entry.path ? ui("dyn.98c0ba048d") : ui("dyn.afcfe76938")}
                          </button>
                          {entry.status === 'untracked' && (
                            <span className="wb-muted">{ui('ui.f08c4a9343')}</span>
                          )}
                        </div>
                        {revertError !== null && revertingPath === null && (
                          <p className="wb-error wb-diff-note">{revertError}</p>
                        )}
                      </>
                    )}
                  </div>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}