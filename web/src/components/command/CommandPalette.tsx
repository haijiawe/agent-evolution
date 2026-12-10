// The command surface: one palette for "go somewhere, do the thing", and one
// shortcut sheet for "what can I press".
//
// It is lazy-loaded by App: most readers never open it, so it must not sit in
// the first-screen chunk. It fetches nothing on its own — the App passes
// `searchAll`, and every navigation leaves through a callback, which keeps the
// component testable without a server.
import { useEffect, useMemo, useRef, useState, type ReactElement } from 'react';
import type { SearchHit, SessionSummary } from '../../api/core/protocol';
import { t as ui } from '../../i18n';
import { formatRelative } from '../nav/format';
import '../../styles/panels/command.css';

export interface CommandPaletteProps {
  open: boolean;
  sessions: readonly SessionSummary[];
  activeId: string | null;
  onClose: () => void;
  onOpenSession: (id: string) => void;
  onNew: () => void;
  onSettings: () => void;
  onOpenHost: () => void;
  onToggleSidebar: () => void;
  onOpenPlan: () => void;
  onOpenChanges: () => void;
  onOpenShortcuts: () => void;
  searchAll: (query: string) => Promise<{ hits: SearchHit[]; truncated?: boolean }>;
}

interface Entry {
  id: string;
  group: string;
  label: string;
  detail?: string;
  hint?: string;
  /** Full value behind a truncated detail; a hover should show what the row cut. */
  title?: string;
  run: () => void;
}

function sessionLabel(session: SessionSummary): string {
  const title = (session.title ?? '').trim();
  return title === '' ? ui('dyn.16abc19987') : title;
}

function Shortcut({ keys, children }: { keys: string; children: string }): ReactElement {
  return (
    <div className="shortcut-row">
      <span className="shortcut-label">{children}</span>
      <span className="shortcut-keys">{keys.split('+').map((key) => <kbd key={key}>{key}</kbd>)}</span>
    </div>
  );
}

export function ShortcutsDialog({ open, onClose }: { open: boolean; onClose: () => void }): ReactElement | null {
  const closeRef = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (!open) return;
    closeRef.current?.focus();
    const onKey = (event: KeyboardEvent): void => {
      if (event.key === 'Escape') {
        // 顶层弹窗优先：这一下只关快捷键表，不能让设置弹窗/命令面板
        // 的 Esc 监听同时把下面的浮层也关掉。
        event.preventDefault();
        event.stopImmediatePropagation();
        onClose();
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [open, onClose]);
  if (!open) return null;
  return (
    <div className="cmdk-backdrop cmdk-backdrop-shortcuts" role="presentation" onMouseDown={(event) => {
      if (event.target === event.currentTarget) onClose();
    }}>
      <section className="cmdk-dialog shortcuts-dialog" role="dialog" aria-modal="true" aria-label={ui('键盘快捷键')}>
        <header className="cmdk-head">
          <span className="cmdk-title">{ui('键盘快捷键')}</span>
          <button ref={closeRef} type="button" className="cmdk-close" onClick={onClose} aria-label={ui('关闭')}>×</button>
        </header>
        <div className="shortcuts-body">
          <h3>{ui('全局')}</h3>
          <Shortcut keys="Ctrl+K">{ui('打开命令面板')}</Shortcut>
          <Shortcut keys="?">{ui('打开这张表')}</Shortcut>
          <Shortcut keys="Alt+N">{ui('新建会话')}</Shortcut>
          <Shortcut keys="Ctrl+B">{ui('折叠或展开左栏')}</Shortcut>
          <Shortcut keys="Esc">{ui('关闭浮层')}</Shortcut>
          <h3>{ui('命令面板')}</h3>
          <Shortcut keys="↑+↓">{ui('移动选择')}</Shortcut>
          <Shortcut keys="Enter">{ui('执行选中的一项')}</Shortcut>
          <h3>{ui('工作台')}</h3>
          <Shortcut keys="Ctrl+S">{ui('保存当前文件')}</Shortcut>
          <p className="shortcuts-note">{ui('只列出真实实现的快捷键；浏览器保留的组合键不在这里冒充可用。')}</p>
        </div>
      </section>
    </div>
  );
}

export function CommandPalette(props: CommandPaletteProps): ReactElement | null {
  const { open, sessions, activeId, onClose } = props;
  const [query, setQuery] = useState('');
  const [active, setActive] = useState(0);
  const [hits, setHits] = useState<SearchHit[]>([]);
  const [searching, setSearching] = useState(false);
  const [searchError, setSearchError] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!open) return;
    setQuery('');
    setActive(0);
    setHits([]);
    setSearchError(null);
    const timer = window.setTimeout(() => inputRef.current?.focus(), 0);
    return () => window.clearTimeout(timer);
  }, [open]);

  const needle = query.trim().toLowerCase();
  useEffect(() => {
    if (!open) return;
    const q = query.trim();
    if (q.length < 2) {
      setHits([]);
      setSearching(false);
      setSearchError(null);
      return;
    }
    let live = true;
    setSearching(true);
    const timer = window.setTimeout(() => {
      props.searchAll(q).then(
        (report) => {
          if (!live) return;
          setHits(report.hits);
          setSearching(false);
          setSearchError(null);
        },
        (error: unknown) => {
          if (!live) return;
          setHits([]);
          setSearching(false);
          setSearchError(error instanceof Error ? error.message : String(error));
        },
      );
    }, 220);
    return () => {
      live = false;
      window.clearTimeout(timer);
    };
  }, [open, query, props.searchAll]);

  const entries = useMemo<Entry[]>(() => {
    const run = (action: () => void): (() => void) => () => {
      onClose();
      action();
    };
    const actions: Entry[] = [
      { id: 'new', group: ui('动作'), label: ui('新建会话'), hint: 'Alt+N', run: run(props.onNew) },
      { id: 'settings', group: ui('动作'), label: ui('打开设置'), run: run(props.onSettings) },
      { id: 'host', group: ui('动作'), label: ui('打开工作台宿主'), run: run(props.onOpenHost) },
      {
        id: 'sidebar',
        group: ui('动作'),
        label: ui('折叠或展开左栏'),
        hint: 'Ctrl+B',
        run: run(props.onToggleSidebar),
      },
      {
        id: 'shortcuts',
        group: ui('动作'),
        label: ui('键盘快捷键'),
        hint: '?',
        run: run(props.onOpenShortcuts),
      },
    ];
    if (activeId !== null) {
      actions.push(
        { id: 'plan', group: ui('动作'), label: ui('打开计划面板'), run: run(props.onOpenPlan) },
        { id: 'changes', group: ui('动作'), label: ui('查看本回合改动'), run: run(props.onOpenChanges) },
      );
    }
    const actionMatches =
      needle === ''
        ? actions
        : actions.filter((entry) => `${entry.label} ${entry.hint ?? ''}`.toLowerCase().includes(needle));

    const localSessions = sessions
      .filter((session) => {
        if (needle === '') return true;
        return `${session.title ?? ''}\n${session.workspace}\n${session.model ?? ''}\n${session.id}`
          .toLowerCase()
          .includes(needle);
      })
      .slice(0, needle === '' ? 6 : 10)
      .map<Entry>((session) => ({
        id: `session:${session.id}`,
        group: ui('会话'),
        label: sessionLabel(session),
        // A fleet of empty titles all read "未命名会话", and the workspace alone
        // often repeats. The age is the cheapest fact that tells two rows apart,
        // and the full path stays in the title attribute when the detail is cut.
        detail: `${formatRelative(session.updatedAt)} · ${session.workspace}`,
        title: session.workspace,
        hint: session.id === activeId ? ui('当前') : undefined,
        run: run(() => props.onOpenSession(session.id)),
      }));

    const messageHits =
      needle.length < 2
        ? []
        : hits.slice(0, 10).map<Entry>((hit, index) => ({
            id: `hit:${hit.sessionId}:${String(hit.seq)}:${String(index)}`,
            group: ui('消息'),
            label: hit.snippet.trim() === '' ? ui('（没有摘要）') : hit.snippet.trim(),
            detail: `${hit.title === '' ? ui('dyn.16abc19987') : hit.title} · #${String(hit.seq)}`,
            run: run(() => props.onOpenSession(hit.sessionId)),
          }));

    return [...actionMatches, ...localSessions, ...messageHits];
  }, [activeId, hits, needle, onClose, props, sessions]);

  useEffect(() => {
    if (active >= entries.length) setActive(entries.length === 0 ? 0 : entries.length - 1);
  }, [active, entries.length]);

  if (!open) return null;

  const activate = (index: number): void => {
    const entry = entries[index];
    if (entry === undefined) return;
    entry.run();
  };

  let lastGroup = '';
  return (
    <div
      className="cmdk-backdrop"
      role="presentation"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <section className="cmdk-dialog" role="dialog" aria-modal="true" aria-label={ui('命令面板')}>
        <header className="cmdk-head">
          <input
            ref={inputRef}
            className="cmdk-input"
            type="text"
            value={query}
            placeholder={ui('输入命令、会话标题或消息内容…')}
            aria-label={ui('命令面板')}
            aria-controls="cmdk-list"
            aria-activedescendant={entries[active] === undefined ? undefined : `cmdk-${entries[active].id}`}
            onChange={(event) => {
              setQuery(event.target.value);
              setActive(0);
            }}
            onKeyDown={(event) => {
              if (event.key === 'Escape') {
                event.preventDefault();
                onClose();
              } else if (event.key === 'ArrowDown') {
                event.preventDefault();
                if (entries.length > 0) setActive((current) => (current + 1) % entries.length);
              } else if (event.key === 'ArrowUp') {
                event.preventDefault();
                if (entries.length > 0) setActive((current) => (current - 1 + entries.length) % entries.length);
              } else if (event.key === 'Enter') {
                event.preventDefault();
                activate(active);
              }
            }}
          />
          <span className="cmdk-esc">Esc</span>
        </header>
        <div className="cmdk-list" id="cmdk-list" role="listbox" aria-label={ui('命令面板结果')}>
          {entries.map((entry, index) => {
            const heading = entry.group === lastGroup ? null : <div className="cmdk-group">{entry.group}</div>;
            lastGroup = entry.group;
            return (
              <div key={entry.id}>
                {heading}
                <button
                  id={`cmdk-${entry.id}`}
                  type="button"
                  role="option"
                  aria-selected={index === active}
                  className={`cmdk-item${index === active ? ' cmdk-item-active' : ''}`}
                  title={entry.title}
                  onMouseEnter={() => setActive(index)}
                  onClick={() => activate(index)}
                >
                  <span className="cmdk-item-label">{entry.label}</span>
                  {entry.detail === undefined ? null : <span className="cmdk-item-detail">{entry.detail}</span>}
                  {entry.hint === undefined ? null : <span className="cmdk-item-hint">{entry.hint}</span>}
                </button>
              </div>
            );
          })}
          {searching && <p className="cmdk-note">{ui('正在搜索消息…')}</p>}
          {!searching && searchError !== null && <p className="cmdk-note cmdk-error">{ui('消息搜索失败：{error}', { error: searchError })}</p>}
          {!searching && searchError === null && entries.length === 0 && <p className="cmdk-note">{ui('没有匹配的命令、会话或消息')}</p>}
        </div>
        <footer className="cmdk-foot">
          <span><kbd>↑</kbd><kbd>↓</kbd> {ui('移动')}</span>
          <span><kbd>Enter</kbd> {ui('打开')}</span>
          <span><kbd>Esc</kbd> {ui('关闭')}</span>
          <span className="cmdk-foot-right">{ui('搜索会查会话消息，不只查标题')}</span>
        </footer>
      </section>
    </div>
  );
}
