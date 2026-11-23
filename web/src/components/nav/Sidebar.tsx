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
  const byWorkspace = new Map<string, SessionSummary[]>();
  for (const session of rest) {
    const list = byWorkspace.get(session.workspace);
    if (list === undefined) byWorkspace.set(session.workspace, [session]);
    else list.push(session);
  }
  const groups = [...byWorkspace.entries()].map(([workspace, list]) => ({ workspace, sessions: list }));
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
  if (status === StatusAwaitingApproval) return '等审批';
  if (status === 'running') return '运行中';
  if (status === 'idle') return '空闲';
  if (status === 'ended') return '已结束';
  if (status === 'aborted') return '已中止';
  return status;
}

export function Sidebar(props: SidebarProps) {
  const { collapsed, sessions, activeId, loading, error, version } = props;
  const { waiting, groups } = useMemo(() => groupSessions(sessions), [sessions]);
  const empty = sessions.length === 0;

  const renderRow = (session: SessionSummary): ReactElement => {
    const active = session.id === activeId;
    // 标题缺席（或为空）时退回 id：左栏不许画空白，也不许编一个「新会话」
    // 当事实——id 虽丑，却是日志里真实存在的身份。完整 id 始终在 hover 的
    // title 属性里，截断的标题也能找回它指的是哪条会话。
    const label = session.title || session.id;
    const title = session.workspace === '' ? session.id : `${shortWorkspace(session.workspace)}\n${session.id}`;
    return (
      <button
        key={session.id}
        type="button"
        className={`nav-session${active ? ' nav-session-active' : ''}`}
        aria-current={active ? 'page' : undefined}
        title={collapsed ? `${session.id} · ${statusWord(session.status)}` : title}
        onClick={() => props.onOpen(session.id)}
      >
        <span className={`nav-dot nav-dot-${statusTone(session.status)}`} aria-hidden="true" />
        {/* 有标题时用正文字体，退回 id 时切等宽小字：两种身份不该长得一样。 */}
        <span className={`nav-session-title${session.title ? '' : ' nav-session-id'}`}>{label}</span>
        <span className="nav-session-time">{formatRelative(session.updatedAt)}</span>
        {collapsed && <span className="nav-sr">{statusWord(session.status)}</span>}
      </button>
    );
  };

  return (
    <nav
      className={`nav${collapsed ? ' nav-collapsed' : ''}`}
      aria-label="会话导航"
      data-collapsed={collapsed ? 'true' : 'false'}
    >
      <div className="nav-brand" title="hearth">
        <span className="nav-brand-mark" aria-hidden="true">
          ⁂
        </span>
        <span className="nav-brand-text">hearth</span>
        {props.onToggleCollapsed !== undefined && (
          <button
            type="button"
            className="nav-toggle"
            data-testid="sidebar-toggle"
            aria-label={collapsed ? '打开侧边栏' : '收起侧边栏'}
            aria-expanded={!collapsed}
            title={collapsed ? '打开侧边栏（Ctrl+B）' : '收起侧边栏（Ctrl+B）'}
            onClick={props.onToggleCollapsed}
          >
            <span aria-hidden="true">{collapsed ? '»' : '«'}</span>
          </button>
        )}
      </div>

      <div className="nav-actions">
        <button type="button" className="nav-action nav-new" title="新会话（Alt+N）" onClick={props.onNew}>
          <span className="nav-glyph" aria-hidden="true">
            +
          </span>
          <span className="nav-action-text">新会话</span>
          <span className="nav-action-hint" aria-hidden="true">
            Alt+N
          </span>
        </button>
      </div>

      <div className="nav-scroll">
        {loading && (
          <p className="nav-note" role="status">
            正在读取会话…
          </p>
        )}

        {error !== null && (
          <div className="nav-error" role="alert">
            <p className="nav-note">读不到会话列表</p>
            <p className="nav-error-detail">{error}</p>
            <button type="button" className="nav-retry" onClick={props.onRetry}>
              重试
            </button>
          </div>
        )}

        {/* Loading and error each own the column: a retry button above a stale
            list would have the reader guess which list they are looking at. */}
        {!loading && error === null && empty && (
          <p className="nav-note">还没有会话。点「新会话」开始第一个。</p>
        )}

        {!loading && error === null && waiting.length > 0 && (
          <section className="nav-group nav-group-waiting" aria-label="等待审批">
            <h2 className="nav-group-title">
              等待审批 <span className="nav-count">{String(waiting.length)}</span>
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
                <span className="nav-group-name">{workspaceName(group.workspace) || '（未记录工作区）'}</span>
              </h2>
              <ul className="nav-list">{group.sessions.map(renderRow)}</ul>
            </section>
          ))}
      </div>

      <div className="nav-foot">
        <button type="button" className="nav-action" title="设置" onClick={props.onSettings}>
          <span className="nav-glyph" aria-hidden="true">
            ⚙
          </span>
          <span className="nav-action-text">设置</span>
        </button>
        <span className="nav-version" title={`版本 ${version}`}>
          {version === '' ? '—' : `v${version.replace(/^v/, '')}`}
        </span>
      </div>
    </nav>
  );
}
