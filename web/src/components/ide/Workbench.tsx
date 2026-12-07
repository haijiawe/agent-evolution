// The three-column workbench: files on the left, one file in the middle, the
// agent on the right.
//
// This component owns layout and nothing else. Every read goes through
// state/workspace/workbench.ts, every piece of chat markup arrives already rendered as
// `agent` (from SessionView, which owns the session store), and the editor is
// EditorPane's business — Monaco when the environment can host it, a textarea
// when it cannot. That split is what lets the same session screen degrade to one
// column below 900px without duplicating the transcript.
//
// The width switch lives here, in `useWideLayout`, because the decision is the
// layout's: in a browser without matchMedia (jsdom, an old embedded view) it
// answers false, and the caller keeps the plain single-column screen it always
// had.
import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { subscribeOpenInWorkbench } from '../../state/workspace/openInWorkbench';
import type { KeyboardEvent, PointerEvent, ReactNode } from 'react';
import { askAboutSelection } from '../../state/composer/ask';
import { WorkbenchStore } from '../../state/workspace/workbench';
import type { FileTab, WorkbenchApi } from '../../state/workspace/workbench';
import { DiffList } from './DiffList';
import { EditorPane } from './EditorPane';
import { FileTree } from './FileTree';
import { SearchPanel } from './SearchPanel';
import { Tabs } from './Tabs';
import { TerminalDock, TerminalPanel } from './TerminalPanel';
import type { TerminalConnect } from './TerminalPanel';
import type { TerminalStore } from '../../state/workspace/terminal';
import { TurnChanges } from './TurnChanges';
import type { TurnChangeTurn } from '../../state/transcript/turnChanges';
import { useWideLayout } from './layout';
import { t as ui } from '../../i18n';


// Re-exported, not redefined: the hook lives in ./layout so that a caller which
// only needs the width decision does not drag this whole module into its chunk.
// Two definitions would be two answers to the same question.
export { WIDE_QUERY, useWideLayout } from './layout';

const TREE_WIDTH = 200;
const GRIP_WIDTH = 6;
const MIN_RIGHT = 320;
/** The centre column's floor, used when the window is small but still wide. */
const MIN_CENTRE = 320;



/**
 * The one sentence above the text, in priority order.
 *
 * A binary file and a truncated read both take the editor out of the writing
 * business, and a save failure is the thing the operator has to act on — so it
 * comes first. All three can be true at once; showing one honestly beats
 * showing three lines nobody reads.
 */
function editorNotice(tab: FileTab): string | null {
  if (tab.saveError !== null) {
    // `conflict` is the one the operator can fix, and the fix is not obvious
    // from the word: it means the file moved under the buffer.
    return tab.saveError.startsWith('conflict:')
      ? ui("dyn.b4e0c98beb", { v1: tab.saveError })
      : tab.saveError;
  }
  if (tab.file === null) return null;
  if (tab.file.binary) return ui("dyn.2ed2a20b36");
  if (tab.file.truncated) {
    return ui("dyn.6574cae398");
  }
  if (tab.saving) return ui("dyn.9ca32f988d");
  if (tab.draft !== null) return ui("dyn.3107fb6886");
  return null;
}

export interface WorkbenchProps {
  sessionId: string;
  /** The session header, built by SessionView so both layouts share one node. */
  head?: ReactNode;
  /** Transcript, banners, approval, composer, status bar — in that order. */
  agent?: ReactNode;
  /**
   * Docked mode: this component is the right-hand panel of the app frame, so the
   * agent column lives in the centre column and is not rendered here.
   *
   * One component for both layouts on purpose. Closing the dock changes a grid
   * track, not the tree: the editor keeps its drafts, its tab order and its
   * scroll position, and Monaco re-lays itself out when the track comes back
   * (automaticLayout is on). Two components would lose all of that on a toggle.
   */
  dock?: boolean;
  /**
   * The dock is a slide-over rather than a column. The tree still opens, but at
   * a phone width it covers the editor instead of squeezing it to 120px.
   */
  compact?: boolean;
  connecting: boolean;
  needsResync: boolean;
  /** Injectable for tests; production leaves it out. */
  api?: WorkbenchApi;
  /** Injectable for tests; production leaves it out and the drawer dials itself. */
  terminalConnect?: TerminalConnect;
  /**
   * The session's one terminal, owned by App. In docked change mode this is the
   * compact drawer under the diff; the terminal tab draws the same store.
   */
  terminal?: TerminalStore;
  /**
   * A monotonically increasing signal from the chat's turn footer: open the
   * per-turn changes view. The workbench may mount after the signal (the dock
   * was closed when the reader clicked), so a non-zero value opens on mount.
   */
  changesRequest?: number;
  /**
   * The turn the footer named along with `changesRequest`. A request can point
   * at an older turn while the list is already open, so this is separate from
   * the counter and is only read when the counter is non-zero.
   */
  changesTurn?: number | null;
  /**
   * What each turn wrote, folded by the session store.
   *
   * The workbench does not read the log itself — it has no session store — so
   * the data is handed in. It is optional because a host that has no session
   * (a test, an embedded view) still gets a working editor; the pane then says
   * there is nothing to jump to rather than showing an empty list as if a turn
   * had written nothing.
   */
  turnChanges?: readonly TurnChangeTurn[];
  /**
   * The newest file write in the session log, folded by the session store.
   *
   * Handed in for the same reason as `turnChanges`: the workbench has no session
   * store, and this is how the pane learns that the file it is showing moved on
   * disk. Optional for hosts without a session — nothing to notice then.
   */
  agentWrite?: { seq: number; path: string } | null;
}

export function Workbench({
  sessionId,
  head = null,
  agent = null,
  dock = false,
  compact = false,
  connecting,
  needsResync,
  api,
  terminalConnect,
  terminal,
  changesRequest,
  changesTurn,
  turnChanges = [],
  agentWrite = null,
}: WorkbenchProps) {
  const store = useMemo(() => {
    const options = api === undefined ? { sessionId } : { sessionId, api };
    return new WorkbenchStore(options);
  }, [sessionId, api]);
  const [focusTurn, setFocusTurn] = useState<number | null>(null);

  useEffect(() => {
    store.start();
  }, [store]);

  // A click in the chat's turn footer is a request to show the per-turn list.
  // The value is a counter, not a boolean: clicking twice for two different
  // turns must open twice, and a remount after a closed dock must still open.
  useEffect(() => {
    if (changesRequest !== undefined && changesRequest > 0) {
      store.openTurns();
      setFocusTurn(changesTurn ?? null);
    }
  }, [changesRequest, changesTurn, store]);

  // 聊天列里的文件引用：这一列是唯一知道「怎么打开一个文件」的地方。请求带着
  // 行号时走 openHit（它会收起差异列表并把编辑器滚到那一行），否则只是开标签。
  useEffect(() => subscribeOpenInWorkbench(sessionId, (request) => {
    if (request.line === undefined) store.openFile(request.path);
    else store.openHit(request.path, request.line);
  }), [sessionId, store]);

  // A write in the log is the only signal this pane gets that the disk moved.
  // The seq is in the dependency list because two writes to one file are two
  // events: keyed on the path alone, the second one would be invisible.
  useEffect(() => {
    if (agentWrite === null) return;
    store.noticedWrite(agentWrite.path);
  }, [store, agentWrite]);

  const state = useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);

  // The dock's product role is "the work site", so the tree is part of the
  // first view: a blank editor with the repository hidden behind a toggle is
  // not a work site, it is an empty room. The tree can still be collapsed, and
  // that choice is local to this pane rather than a fact about the session.
  const [treeOpen, setTreeOpen] = useState(true);
  // At a phone's slide-over width the tree and the editor cannot share a row
  // (200px of tree leaves 120px of code). The tree becomes an overlay; picking
  // a file closes it so the editor is visible without a second tap.
  const narrowTree = useWideLayout('(max-width: 520px)');
  // Code is read by its line structure: a wrapped `build` line is no longer the
  // line git or the agent wrote. Wrapping stays available as an explicit toggle
  // for prose files and narrow panes.
  const [wrap, setWrap] = useState(false);
  const [rightWidth, setRightWidth] = useState(420);
  const [dragging, setDragging] = useState(false);
  // Restoring is a click, not a state of the session: which row is waiting and
  // what the server said about the last attempt belong to this render.
  const [reverting, setReverting] = useState<string | null>(null);
  const [revertError, setRevertError] = useState<string | null>(null);
  // Closed by default: a terminal is a tool you ask for, and an open socket per
  // session view would be a connection nobody opened.
  const [terminalOpen, setTerminalOpen] = useState(false);
  const drag = useRef<{ x: number; width: number } | null>(null);

  // Dragging is tracked on the window, not on the grip, so the pointer may leave
  // the six-pixel handle without ending the gesture.
  useEffect(() => {
    if (!dragging) return;
    const move = (event: globalThis.PointerEvent): void => {
      const start = drag.current;
      if (start === null) return;
      const ceiling = Math.max(MIN_RIGHT, window.innerWidth - TREE_WIDTH - MIN_CENTRE);
      const next = start.width + (start.x - event.clientX);
      setRightWidth(Math.min(ceiling, Math.max(MIN_RIGHT, next)));
    };
    const end = (): void => {
      drag.current = null;
      setDragging(false);
    };
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', end);
    return () => {
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', end);
    };
  }, [dragging]);

  function grab(event: PointerEvent<HTMLDivElement>): void {
    drag.current = { x: event.clientX, width: rightWidth };
    setDragging(true);
  }

  // The same resize from the keyboard: a separator that only answers a mouse
  // drag is unusable with the keyboard, and this is a splitter, not a decoration.
  function nudge(event: KeyboardEvent<HTMLDivElement>): void {
    if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
    event.preventDefault();
    const step = event.key === 'ArrowLeft' ? 24 : -24;
    setRightWidth((width) => Math.max(MIN_RIGHT, width + step));
  }

  const tab = state.open.find((entry) => entry.path === state.activePath) ?? null;
  // How many tabs have a draft. The button only exists when the answer is not
  // zero: a permanent "save all" next to one clean tab is a button that teaches
  // the operator to ignore buttons.
  const dirtyCount = state.open.filter((entry) => entry.draft !== null).length;

  // One view at a time. Three separate toggle buttons read as a second tab
  // row underneath the dock's tabs; a single labelled select keeps the
  // hierarchy to one tab layer and leaves the toolbar for actions.
  const view = state.showTurns ? 'turns' : state.showDiff ? 'diff' : 'editor';
  function chooseView(next: string): void {
    if (next === 'turns') {
      if (!state.showTurns) store.toggleTurns();
      return;
    }
    if (next === 'diff') {
      if (!state.showDiff) store.toggleDiff();
      return;
    }
    if (state.showTurns) store.toggleTurns();
    if (state.showDiff) store.toggleDiff();
  }

  // The two change modes share one node so the docked split can wrap either
  // without repeating the diff's callbacks twice.
  const changePane: ReactNode =
    state.showTurns ? (
      <TurnChanges
        turns={turnChanges}
        targetTurn={focusTurn}
        focusKey={changesRequest}
        onOpen={(path, line) => {
          store.openHit(path, line);
        }}
      />
    ) : state.showDiff ? (
      <DiffList
        files={state.diff}
        loading={state.diffLoading}
        error={state.diffError}
        fileDiff={state.fileDiff}
        onOpenFile={(path) => {
          store.openFromDiff(path);
        }}
        onRetry={() => {
          store.refreshDiff();
        }}
        onToggleLines={(path) => {
          store.toggleFileDiff(path);
        }}
        onHideLines={() => {
          store.hideFileDiff();
        }}
        onRetryLines={(path) => {
          store.retryFileDiff(path);
        }}
        revertingPath={reverting}
        revertError={revertError}
        onRevert={(path) => {
          // The progress and the refusal live here rather than in the
          // store: they are about one click, and the row that asked is
          // often not an open tab, so a message parked on a tab would be
          // a message nobody sees.
          setReverting(path);
          setRevertError(null);
          void store.revertToCommitted(path).then((refusal) => {
            setReverting(null);
            setRevertError(refusal);
          });
        }}
      />
    ) : null;

  // The track count has to follow the children: a collapsed tree is not a
  // zero-width column, it is a column that is not rendered, or the grid would
  // place the centre pane in the 0px track.
  // Docked: no agent track and no grip, because the agent is the centre column
  // of the frame and its width belongs to the frame's own grip.
  const columns = dock
    ? treeOpen
      ? `${String(TREE_WIDTH)}px minmax(0, 1fr)`
      : 'minmax(0, 1fr)'
    : treeOpen
      ? `${String(TREE_WIDTH)}px minmax(0, 1fr) ${String(GRIP_WIDTH)}px ${String(rightWidth)}px`
      : `minmax(0, 1fr) ${String(GRIP_WIDTH)}px ${String(rightWidth)}px`;
  const shellClass = ['wb-shell', dock ? 'wb-dock' : '', compact ? 'wb-compact' : '', dragging ? 'wb-dragging' : '']
    .filter((part) => part !== '')
    .join(' ');

  return (
    <div className={shellClass}>
      <div className="wb-toolbar">
        {dock && head !== null && <div className="wb-canvas-head">{head}</div>}
        {!dock && head}
        <div className="wb-tools">
          <button
            type="button"
            className="button button-ghost"
            aria-expanded={treeOpen}
            title={treeOpen ? ui("dyn.4ef805e9f9") : ui("dyn.45ec32aeec")}
            onClick={() => {
              setTreeOpen((open) => !open);
            }}
          >
            {treeOpen ? ui("dyn.5fad9463b8") : ui("dyn.4f99b824f8")}
          </button>
          {view === 'editor' && (
            <button
              type="button"
              className={wrap ? 'button button-primary' : 'button button-ghost'}
              aria-pressed={wrap}
              title={wrap ? ui('codeBlock.unwrap') : ui('codeBlock.wrap')}
              onClick={() => {
                setWrap((on) => !on);
              }}
            >
              {wrap ? ui('codeBlock.unwrap') : ui('codeBlock.wrap')}
            </button>
          )}
          <span className="wb-view">
            <span className="wb-view-label">{ui('ui.wb-view')}</span>
            <span className="wb-view-select-wrap">
              <select
                className="wb-view-select"
                aria-label={ui('ui.wb-view')}
                value={view}
                onChange={(event) => {
                  chooseView(event.target.value);
                }}
              >
                <option value="editor">{ui('ui.49deaf7da2')}</option>
                <option value="turns">{ui('ui.3d32e0a3a6')}</option>
                <option value="diff">{ui('ui.aaef5de1ad')}</option>
              </select>
            </span>
          </span>
          {/* 停靠时终端由外层停靠页签承载；这里再放一个入口会让右栏出现两个「终端」。 */}
          {!dock && (
            <button
              type="button"
              className={terminalOpen ? 'button button-primary' : 'button button-ghost'}
              aria-pressed={terminalOpen}
              title={ui('ui.4487ef9657')}
              onClick={() => {
                setTerminalOpen((open) => !open);
              }}
            >{ui('ui.7f55a26d7d')}</button>
          )}
          {dirtyCount > 0 && (
            <button
              type="button"
              className="button button-ghost"
              title={ui('ui.8a73bfc29e')}
              onClick={() => {
                void store.saveAll();
              }}
            >{ui('ui.bcbdc0c95e')}{dirtyCount}）
            </button>
          )}
          <span className="wb-link-state" title={ui('ui.4e64bea7d0')}>
            {connecting ? ui("status.connecting") : ui("status.live")}
          </span>
          {needsResync && <span className="wb-link-state wb-warn">{ui('ui.2183406a56')}</span>}
        </div>
      </div>

      <div className="wb-body" style={{ gridTemplateColumns: columns }}>
        {treeOpen && (
          <aside className="wb-pane wb-pane-tree">
            <SearchPanel
              search={state.search}
              onSearch={(query) => {
                store.search(query);
              }}
              onClear={() => {
                store.clearSearch();
              }}
              onOpenHit={(path, line) => {
                store.openHit(path, line);
                if (narrowTree) setTreeOpen(false);
              }}
            />
            {state.search === null && (
              <FileTree
                dirs={state.dirs}
                expanded={state.expanded}
                activePath={state.activePath}
                onToggleDir={(path) => {
                  store.toggleDir(path);
                }}
                onOpenFile={(path) => {
                  store.openFile(path);
                  if (narrowTree) setTreeOpen(false);
                }}
              />
            )}
          </aside>
        )}

        <section className="wb-pane wb-centre" aria-label={ui('ui.86362a82bf')}>
          {changePane !== null ? (
            dock && terminal !== undefined ? (
              <div className="wb-change-split">
                <div className="wb-change-main">{changePane}</div>
                <TerminalDock store={terminal} />
              </div>
            ) : (
              changePane
            )
          ) : (
            <>
              <Tabs
                open={state.open}
                activePath={state.activePath}
                onSelect={(path) => {
                  store.setActive(path);
                }}
                onClose={(path) => {
                  store.closeFile(path);
                }}
              />
              <div className="wb-editor-slot">
                {state.pendingClose !== null && (
                  <div className="wb-confirm" role="alert">
                    <p>
                      <span className="mono">{state.pendingClose}</span>{ui('ui.56375bafee')}</p>
                    <div className="wb-confirm-actions">
                      <button
                        type="button"
                        className="button button-ghost"
                        onClick={() => {
                          store.cancelClose();
                        }}
                      >{ui('ui.3a481bc764')}</button>
                      <button
                        type="button"
                        className="button button-primary"
                        onClick={() => {
                          store.confirmClose();
                        }}
                      >{ui('ui.c0ab553800')}</button>
                    </div>
                  </div>
                )}
                {/* 空态只说一句读者此刻要知道的事。保存键、日志口径、改动列表这些
                    是真的，但它们是「想知道时再看」的说明，常驻一整段会把空面板变成
                    一页说明书——所以收进 details，默认折起。 */}
                {tab === null && (
                  <div className="wb-empty">
                    {dock && <p className="wb-empty-title">{ui('ui.80a697fce7')}</p>}
                    <p>
                      {dock
                        ? ui("dyn.c69a604dc6")
                        : ui("dyn.f1c183cef0")}
                    </p>
                    <details className="wb-empty-more">
                      <summary>{ui('ui.1b8f67dcd9')}</summary>
                      <p>{ui('ui.d58a11af0e')}</p>
                    </details>
                  </div>
                )}
                {tab !== null && tab.loading && <p className="wb-empty">{ui('ui.62e5156191')}{tab.path}…</p>}
                {tab !== null && tab.error !== null && (
                  <div className="wb-empty wb-error">
                    <p>{tab.error}</p>
                    <button
                      type="button"
                      className="button button-ghost"
                      onClick={() => {
                        store.openFile(tab.path);
                      }}
                    >{ui('ui.e2d53a6d3a')}</button>
                  </div>
                )}
                {tab !== null && tab.file !== null && (
                  <EditorPane
                    path={tab.file.path}
                    text={tab.draft ?? tab.file.text}
                    readOnly={tab.file.binary || tab.file.truncated}
                    wrap={wrap}
                    // A reveal belongs to the path it was recorded for: a line
                    // number left over from a search hit would otherwise jump the
                    // reader to line 40 of whatever file they opened next.
                    revealLine={state.reveal?.path === tab.path ? state.reveal.line : null}
                    onRevealed={() => {
                      store.clearReveal();
                    }}
                    onChange={(text) => {
                      store.editFile(tab.path, text);
                    }}
                    onSave={() => {
                      void store.saveFile(tab.path);
                    }}
                    onAskSelection={askAboutSelection}
                    // 标记只属于被问过的那个路径：换文件时旧答案不能贴到新文件上。
                    changed={state.changes?.path === tab.path ? state.changes.lines : null}
                    changedTruncated={state.changes?.path === tab.path && state.changes.truncated}
                    onRevertFile={() => {
                      void store.revertToCommitted(tab.path);
                    }}
                    reverting={tab.saving}
                    outsideChange={state.outsideWrite === tab.path}
                    notice={editorNotice(tab)}
                  />
                )}
              </div>
            </>
          )}
        </section>

        {!dock && (
          <>
            <div
              className="wb-grip"
              role="separator"
              aria-orientation="vertical"
              aria-label={ui('ui.56b2bec14e')}
              tabIndex={0}
              onPointerDown={grab}
              onKeyDown={nudge}
            />

            <aside className="wb-pane wb-pane-agent">{agent}</aside>
          </>
        )}
      </div>

      {/* 停靠模式的终端是外层 DockPanel 的 terminal 页；这里只在非停靠布局里
          画 Workbench 自己的底部抽屉，免得同一会话里出现两个终端入口。 */}
      {!dock && terminalOpen && (
        <section className="wb-drawer" aria-label={ui('ui.7f55a26d7d')}>
          <TerminalPanel sessionId={sessionId} connect={terminalConnect} />
        </section>
      )}
    </div>
  );
}
