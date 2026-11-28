// Left navigation column: brand, new-session action, sessions grouped by
// workspace, a pinned settings control and the version.
//
// Shape borrowed from @deepseek-ai/dsh-client-ui-sidebar 0.2.2-rc.5
// (src/client/SidebarRoot.tsx, MIT, Copyright (c) 2025 DeepSeek): a column that
// collapses to a 56px icon rail where each wide-only control becomes one icon
// with the same label as its tooltip, and a foot-pinned settings row. Only the
// geometry is borrowed — the plugin runtime, panel registry and brand assets
// (fonts, whale mark, DSH name/badge) are not.
//
// This component is presentation only: every fact arrives as a prop and every
// action leaves as a callback. It fetches nothing, so a test can drive every
// state without a server.
import { useMemo, type ReactElement } from 'react';
import type { SessionSummary } from '../../api/protocol';
import { StatusAwaitingApproval } from '../../api/protocol';
import { formatRelative, shortWorkspace, workspaceName } from './format';
import '../../styles/nav.css';
import { t as ui } from '../../i18n';


export interface SidebarProps {
  collapsed: boolean;
  sessions: SessionSummary[];
  activeId: string | null;
  loading: boolean;
  error: string | null;
  onOpen: (id: string) => void;
  onNew: () => void;
  onSettings: () => void;
  onRetry: () => void;
  version: string;
  /**
   * Collapse/expand the column. Optional so a caller that owns the flag some
   * other way can omit it, but the App passes it: below the auto-collapse line
   * the rail is the default, and without a visible button a mouse-only reader
   * could never get the navigation back (Mod+B is not discoverable).
   */
  onToggleCollapsed?: () => void;
}

interface Group {
  workspace: string;
  sessions: SessionSummary[];
}

/**
 * A workspace's grouping identity.
 *
 * Windows hands out the same directory in more than one spelling: `\\?\E:\x`
 * is the long-path form of `E:\x`, and `/` and `\` are interchangeable. Grouping
 * on the raw string splits one project into two identical headers. The key
 * normalizes those spellings; the header still carries a human-readable path.
 */
function workspaceKey(workspace: string): string {
  let path = workspace.trim();
  if (path.startsWith('\\\\?\\UNC\\')) path = `\\\\${path.slice(8)}`;
  else if (path.startsWith('\\\\?\\')) path = path.slice(4);
  path = path.replace(/[\\/]+/g, '/').replace(/\/$/, '');
  // Drive-letter paths are case-insensitive on Windows; POSIX paths are not.
  return /^[A-Za-z]:\//.test(path) ? path.toLowerCase() : path;
}

/** The path shown in the group's tooltip, without the long-path prefix. */
function workspaceTitle(workspace: string): string {
  const path = workspace.trim();
  if (path.startsWith('\\\\?\\UNC\\')) return `\\\\${path.slice(8)}`;
  if (path.startsWith('\\\\?\\')) return path.slice(4);
  return path;
}

/**
 * groupSessions splits the list per workspace (most recently touched workspace
 * first) and lifts every session that waits for an approval to the very top.
 *
 * "Top" means the top of the whole column, not of its group: an approval is the
 * one thing in this column that blocks on the person reading it, and a group
 * header can be scrolled off-screen. The order inside each bucket is preserved
 * (the server already sorts by updatedAt), so paging stays stable.
 */
export function groupSessions(sessions: SessionSummary[]): { waiting: SessionSummary[]; groups: Group[] } {
  const waiting = sessions.filter((session) => session.status === StatusAwaitingApproval);
  const rest = sessions.filter((session) => session.status !== StatusAwaitingApproval);
  const byWorkspace = new Map<string, Group>();
  for (const session of rest) {
    const key = workspaceKey(session.workspace);
    const group = byWorkspace.get(key);
    if (group === undefined) {
      byWorkspace.set(key, { workspace: workspaceTitle(session.workspace), sessions: [session] });
    } else {
      group.sessions.push(session);
    }
  }
  const groups = [...byWorkspace.values()];
  return { waiting, groups };
}

/** The status dot's tone: a waiting row is the only one allowed to shout. */
function statusTone(status: string): 'wait' | 'busy' | 'good' | 'muted' {
  if (status === StatusAwaitingApproval) return 'wait';
  if (status === 'running') return 'busy';
  if (status === 'idle') return 'good';
  // ended / aborted / anything a newer server adds: the dot still means
  // "not live", and an unknown status is never rendered as an error.
  return 'muted';
}

function statusWord(status: string): string {
  if (status === StatusAwaitingApproval) return ui("dyn.1d4631e011");
  if (status === 'running') return ui("status.running");
  if (status === 'idle') return ui("status.idle");
  if (status === 'ended') return ui("status.ended");
  if (status === 'aborted') return ui("status.aborted");
  return status;
}

export function Sidebar(props: SidebarProps) {
  const { collapsed, sessions, activeId, loading, error, version } = props;
  const { waiting, groups } = useMemo(() => groupSessions(sessions), [sessions]);
  const empty = sessions.length === 0;

  const renderRow = (session: SessionSummary): ReactElement => {
    const active = session.id === activeId;
    // 标题缺席时写「未命名会话」，不把日志 id 抬到标题位置。id 仍是会话在
    // 日志里的真身份，完整地留在 hover 的 title 里；把 s_xxx 当作读者扫视的
    // 第一行，只是在把内部命名当成内容。没有标题的会话靠相对时间区分。
    const hasTitle = (session.title ?? '').trim() !== '';
    const label = hasTitle ? (session.title ?? '') : ui("dyn.16abc19987");
    const when = formatRelative(session.updatedAt);
    // 折叠成 56px 的图标轨道后，行里只剩状态点；标题本身也被 CSS 隐掉。此时
    // tooltip 若只给日志 id，十个会话看起来就是十个点。宽轨里标题会被省略号
    // 截断，同样需要完整标题。两种形态都把 label 放在第一行。
    const title = collapsed
      ? `${label}\n${when} · ${statusWord(session.status)}\n${session.id}`
      : `${label}\n${session.workspace === '' ? '' : shortWorkspace(session.workspace) + '\n'}${session.id}`;
    return (
      <button
        key={session.id}
        type="button"
        className={`nav-session${active ? ' nav-session-active' : ''}`}
        data-session-id={session.id}
        aria-current={active ? 'page' : undefined}
        title={title}
        onClick={() => props.onOpen(session.id)}
      >
        <span className={`nav-dot nav-dot-${statusTone(session.status)}`} aria-hidden="true" />
        <span
          className={`nav-session-title${hasTitle ? '' : ' nav-session-untitled'}`}
        >
          {label}
        </span>
        <span className="nav-session-time">{formatRelative(session.updatedAt)}</span>
        {collapsed && <span className="nav-sr">{statusWord(session.status)}</span>}
      </button>
    );
  };

  return (
    <nav
      className={`nav${collapsed ? ' nav-collapsed' : ''}`}
      aria-label={ui('ui.3c21a680d8')}
      data-collapsed={collapsed ? 'true' : 'false'}
    >
      <div className="nav-brand" title="hearth">
        <span className="nav-brand-mark" aria-hidden="true">
          h
        </span>
        <span className="nav-brand-text">hearth</span>
        {props.onToggleCollapsed !== undefined && (
          <button
            type="button"
            className="nav-toggle"
            data-testid="sidebar-toggle"
            aria-label={collapsed ? ui("ui.ef97660135") : ui("dyn.364ffce5a1")}
            aria-expanded={!collapsed}
            title={collapsed ? ui("ui.589a159954") : ui("dyn.405d8088bb")}
            onClick={props.onToggleCollapsed}
          >
            <span aria-hidden="true">{collapsed ? '»' : '«'}</span>
          </button>
        )}
      </div>

      <div className="nav-actions">
        <button type="button" className="nav-action nav-new" title={ui('ui.b144069960')} onClick={props.onNew}>
          <span className="nav-glyph" aria-hidden="true">
            +
          </span>
          <span className="nav-action-text">{ui('ui.db44360cd0')}</span>
          <span className="nav-action-hint" aria-hidden="true">
            Alt+N
          </span>
        </button>
      </div>

      <div className="nav-scroll">
        {loading && (
          <p className="nav-note" role="status">{ui('ui.7831691938')}</p>
        )}

        {error !== null && (
          <div className="nav-error" role="alert">
            <p className="nav-note">{ui('ui.3cb84813b3')}</p>
            <p className="nav-error-detail">{error}</p>
            <button type="button" className="nav-retry" onClick={props.onRetry}>{ui('ui.e2d53a6d3a')}</button>
          </div>
        )}

        {/* Loading and error each own the column: a retry button above a stale
            list would have the reader guess which list they are looking at. */}
        {!loading && error === null && empty && (
          <p className="nav-note">{ui('ui.64b2e8ca5d')}</p>
        )}

        {!loading && error === null && waiting.length > 0 && (
          <section className="nav-group nav-group-waiting" aria-label={ui('ui.db94267569')}>
            <h2 className="nav-group-title">{ui('ui.db94267569')}<span className="nav-count">{String(waiting.length)}</span>
            </h2>
            <ul className="nav-list">{waiting.map(renderRow)}</ul>
          </section>
        )}

        {!loading &&
          error === null &&
          groups.map((group) => (
            <section className="nav-group" key={group.workspace} aria-label={group.workspace}>
              <h2 className="nav-group-title" title={group.workspace}>
                {/* 文件夹是个纯 CSS 画的线框图标：emoji 在深色底上是彩色的，
                    和这一列的线条图标不是一套。 */}
                <span className="nav-folder" aria-hidden="true" />
                <span className="nav-group-name">{workspaceName(group.workspace) || ui("dyn.2a5a3f2383")}</span>
              </h2>
              <ul className="nav-list">{group.sessions.map(renderRow)}</ul>
            </section>
          ))}
      </div>

      <div className="nav-foot">
        <button type="button" className="nav-action" title={ui('ui.7debf9cb03')} onClick={props.onSettings}>
          <span className="nav-glyph" aria-hidden="true">
            ⚙
          </span>
          <span className="nav-action-text">{ui('ui.7debf9cb03')}</span>
        </button>
        <span className="nav-version" title={ui("dyn.372fd13547", { v1: version })}>
          {version === '' ? '—' : `v${version.replace(/^v/, '')}`}
        </span>
      </div>
    </nav>
  );
}
