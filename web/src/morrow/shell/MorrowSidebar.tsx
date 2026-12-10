// Derived from youyuwangzi0001/Morrow@1cc508d (MIT). See ../LICENSE.
//
// 左栏（Wave 2）：新建 34px、搜索位 32px 的槽、分组头、会话行 30px、页脚设置行 30px。
// 结构取自 Morrow 的 features/shell.tsx Sidebar，只保留 Agent Evolution 有数据的两组
// （项目 / 临时）——置顶、归档、文件树在 Agent Evolution 没有对应数据，因此不画假控件。
import { useEffect, useRef, useState } from 'react';
import type { JSX, RefObject } from 'react';
import { FolderIcon, PlusIcon, SearchIcon, SettingsIcon, CloseIcon } from '../shared/icons';
import type { MorrowShellModel, NavSession } from '../shared/types';
import { t as ui } from '../../i18n';

export interface MorrowSidebarProps {
  model: MorrowShellModel;
  /** 窄屏抽屉打开时由外壳置 true；桌面三栏下没有效果。 */
  open?: boolean;
  /** 窄屏抽屉的关闭入口；不传就不画关闭按钮。 */
  onClose?: () => void;
  onNewSession: () => void;
  onOpenSession: (id: string) => void;
  onOpenSettings: () => void;
  /** 本地筛选：输入框的值与回调，由外壳持有状态。 */
  query: string;
  onQueryChange: (next: string) => void;
  searchRef: RefObject<HTMLInputElement | null>;
  /** Command palette (Ctrl K). */
  onOpenPalette: () => void;
  /**
   * Optional team / delivery / schedule shortcuts. The production host omits
   * them (General + Coding only); the standalone Morrow preview still passes
   * them, so the panel stays usable there instead of losing its navigation.
   */
  boardCount?: number;
  onOpenBoards?: () => void;
  presentCount?: number;
  onOpenPresents?: () => void;
  scheduleCount?: number;
  onOpenSchedules?: () => void;
  /**
   * 提交改名。**只在用户确认时调用**（Enter 或失焦且有改动）；
   * Escape 与空白输入都只结束编辑，不发请求——一个空名字不该写进日志。
   * 输入框由这一层持有，因为它是左栏的行内状态，不是外壳的状态。
   */
  onRename: (id: string, title: string) => void;
  /**
   * 归档一行。**不删行**：归档是「不再开始新工作」的声明，不是删除
   * （events-v1 §4.0），所以行还在，只是标成已归档、标题压暗。
   */
  onArchive: (id: string) => void;
  /**
   * 删除一行。**破坏性**，所以左栏自己先要一次二次确认：按钮点下去变成
   * 「确认删除」，再点一次才真的调这里。删除没有撤销——日志就是会话本身。
   */
  onDelete: (id: string) => void;
}

/** 分组按 sessions 里第一次出现的顺序，不重排：顺序是数据，不是样式。 */
export function groupSessions(
  sessions: readonly NavSession[],
): Array<{ label: string; items: NavSession[] }> {
  const groups: Array<{ label: string; items: NavSession[] }> = [];
  for (const session of sessions) {
    const existing = groups.find((group) => group.label === session.group);
    if (existing === undefined) {
      groups.push({ label: session.group, items: [session] });
    } else {
      existing.items.push(session);
    }
  }
  return groups;
}

export function MorrowSidebar({
  model,
  open = false,
  onClose,
  onNewSession,
  onOpenSession,
  onOpenSettings,
  query,
  onQueryChange,
  searchRef,
  onOpenPalette,
  boardCount = 0,
  onOpenBoards,
  presentCount = 0,
  onOpenPresents,
  scheduleCount = 0,
  onOpenSchedules,
  onRename,
  onArchive,
  onDelete,
}: MorrowSidebarProps): JSX.Element {
  const groups = groupSessions(model.sessions);
  // 删除的二次确认：哪一行在等第二次点击。null 表示没有。
  const [confirmingId, setConfirmingId] = useState<string | null>(null);
  // 就地改名：哪一行在编辑、编辑中的草稿。null 表示没有行在编辑。
  const [editingId, setEditingId] = useState<string | null>(null);
  const [draft, setDraft] = useState('');
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (editingId === null) return undefined;
    // 进入编辑就聚焦并全选：双击改名的人想要的是「直接打字」。
    const timer = window.setTimeout(() => {
      inputRef.current?.focus();
      inputRef.current?.select();
    }, 0);
    return () => {
      window.clearTimeout(timer);
    };
  }, [editingId]);

  const beginRename = (id: string, current: string): void => {
    setEditingId(id);
    setDraft(current);
  };

  const commitRename = (id: string, current: string): void => {
    const next = draft.trim();
    setEditingId(null);
    // 没改、或者改成了空白：都不发请求。空白标题会被服务端 422 拒绝，
    // 与其让它跑一趟再弹错，不如在这里就结束。
    if (next === '' || next === current) return;
    onRename(id, next);
  };
  const countHint = (count: number, one: string, many: string, none: string): string =>
    count === 0 ? ui(none) : ui(count === 1 ? one : many, { v1: String(count) });
  // 分组名是外壳给的显示值（今天/昨天/更早），不是用户标题；换语言时只翻标签，
  // 分组本身仍按原始字符串归并，避免同一组在切换语言后被拆成两段。
  const groupLabel = (label: string): string => {
    if (label === '今天') return ui('morrow.sidebar.group.today');
    if (label === '昨天') return ui('morrow.sidebar.group.yesterday');
    if (label === '更早') return ui('morrow.sidebar.group.earlier');
    if (label === '项目') return ui('morrow.sidebar.group.projects');
    if (label === '临时') return ui('morrow.sidebar.group.scratch');
    return label;
  };
  // demo fixture 存的是写死的显示串，真实会话走 adapter 的 relativeTime。
  // 这里只翻外壳能识别的几种相对时间，日期和轮次原样保留。
  const metaLabel = (meta: string): string => {
    if (meta === '昨天') return ui('morrow.relative.yesterday');
    if (meta === '周一') return ui('morrow.relative.monday');
    const hours = /^(\d+) 小时前$/.exec(meta);
    if (hours?.[1] !== undefined) return ui('morrow.relative.hours', { v1: hours[1] });
    const minutes = /^(\d+) 分钟前$/.exec(meta);
    if (minutes?.[1] !== undefined) return ui('morrow.relative.minutes', { v1: minutes[1] });
    return meta;
  };
  return (
    <aside id="morrow-sidebar" className={['sidebar', open ? 'is-open' : ''].filter(Boolean).join(' ')} aria-label={ui('morrow.sidebar.aria')}>
      {onClose === undefined ? null : (
        <button
          type="button"
          className="sb-mobile-close"
          onClick={onClose}
          title={ui('morrow.sidebar.close')}
          aria-label={ui('morrow.sidebar.close')}
        >
          <CloseIcon size={15} />
        </button>
      )}
      <button type="button" className="sb-new" onClick={onNewSession}>
        <PlusIcon />
        <span className="sb-new-label">{ui('morrow.sidebar.new')}</span>
        <span className="sb-new-kbd mo-mono" aria-hidden="true">
          Ctrl N
        </span>
      </button>

      {/* Morrow 这里是「搜索或运行命令」按钮。Agent Evolution 一度并排画了两个控件：一个开
          命令面板的按钮、一个只筛标题的输入框。同一行、同一视觉、两件事，所以合成一个：
          左边图标按钮开面板（发现路径），中间输入框筛标题，右侧仍是 Ctrl K 的提示。
          Ctrl K 本身由外壳的 keydown 管，不依赖这里的焦点。 */}
      <div className="sb-search">
        <button
          type="button"
          className="sb-palette-trigger"
          onClick={onOpenPalette}
          title={ui('morrow.sidebar.palette')}
          aria-label={ui('morrow.sidebar.paletteAria')}
        >
          <SearchIcon />
        </button>
        <input
          ref={searchRef}
          className="sb-search-input"
          type="search"
          value={query}
          placeholder={ui('morrow.sidebar.searchPlaceholder')}
          aria-label={ui('morrow.sidebar.searchAria')}
          onChange={(event) => onQueryChange(event.target.value)}
        />
        <span className="sb-search-kbd mo-mono" aria-hidden="true">
          Ctrl K
        </span>
      </div>

      {onOpenBoards === undefined ? null : (
        <button
          type="button"
          className="sb-projects"
          onClick={onOpenBoards}
          title={ui('morrow.sidebar.teamsTitle')}
        >
          <FolderIcon />
          <span className="sb-projects-label">{ui('morrow.sidebar.teams')}</span>
          <span className="sb-projects-hint mo-mono" aria-hidden="true">
            {countHint(boardCount, 'morrow.sidebar.teams.one', 'morrow.sidebar.teams.many', 'morrow.sidebar.teams.none')}
          </span>
        </button>
      )}

      {onOpenPresents === undefined ? null : (
        <button
          type="button"
          className="sb-projects"
          onClick={onOpenPresents}
          title={ui('morrow.sidebar.presentsTitle')}
        >
          <FolderIcon />
          <span className="sb-projects-label">{ui('morrow.sidebar.presents')}</span>
          <span className="sb-projects-hint mo-mono" aria-hidden="true">
            {countHint(presentCount, 'morrow.sidebar.presents.one', 'morrow.sidebar.presents.many', 'morrow.sidebar.presents.none')}
          </span>
        </button>
      )}

      {onOpenSchedules === undefined ? null : (
        <button
          type="button"
          className="sb-projects"
          onClick={onOpenSchedules}
          title={ui('morrow.sidebar.schedulesTitle')}
        >
          <FolderIcon />
          <span className="sb-projects-label">{ui('morrow.sidebar.schedules')}</span>
          <span className="sb-projects-hint mo-mono" aria-hidden="true">
            {countHint(scheduleCount, 'morrow.sidebar.schedules.one', 'morrow.sidebar.schedules.many', 'morrow.sidebar.schedules.none')}
          </span>
        </button>
      )}

      <nav className="sb-nav" aria-label={ui('morrow.sidebar.nav')}>
        {groups.length === 0 ? (
          <div className="sb-empty">
            <p className="sb-empty-title">{ui('morrow.sidebar.emptyTitle')}</p>
            <p className="sb-empty-hint">{ui('morrow.sidebar.emptyHint')}</p>
          </div>
        ) : (
          groups.map((group) => (
            <section key={group.label} className="sb-group" aria-label={ui('morrow.sidebar.groupAria', { v1: groupLabel(group.label) })}>
              <h2 className="sb-group-head">{groupLabel(group.label)}</h2>
              <ul className="sb-session-list">
                {group.items.map((session) => (
                  <li
                    key={session.id}
                    className={[
                      'sb-session',
                      session.id === model.activeSessionId ? 'is-active' : '',
                      session.archived === true ? 'is-archived' : '',
                    ]
                      .filter(Boolean)
                      .join(' ')}
                  >
                    {editingId === session.id ? (
                      <input
                        ref={inputRef}
                        className="sb-session-input"
                        value={draft}
                        aria-label={ui('morrow.sidebar.renameAria', { v1: session.title })}
                        maxLength={80}
                        onChange={(event) => {
                          setDraft(event.target.value);
                        }}
                        onBlur={() => {
                          commitRename(session.id, session.title);
                        }}
                        onKeyDown={(event) => {
                          if (event.key === 'Enter') {
                            event.preventDefault();
                            commitRename(session.id, session.title);
                          } else if (event.key === 'Escape') {
                            event.preventDefault();
                            // Escape 只结束编辑：不发请求，名字保持原样。
                            setEditingId(null);
                          }
                        }}
                      />
                    ) : (
                    <button
                      type="button"
                      className="sb-session-main"
                      aria-current={session.id === model.activeSessionId ? 'true' : undefined}
                      title={session.title + ui('morrow.sidebar.renameHint')}
                      onClick={() => {
                        onOpenSession(session.id);
                      }}
                      onDoubleClick={() => {
                        // 占位词不是用户起的名字：重命名从空串开始。
                        beginRename(session.id, session.untitled === true ? '' : session.title);
                      }}
                    >
                      <span className="sb-session-title mo-truncate">{session.title}</span>
                      {session.attention === true ? (
                        <span className="sb-session-flag is-attention" aria-label={ui('morrow.sidebar.attention')} />
                      ) : session.running === true ? (
                        <span className="sb-session-flag is-running" aria-label={ui('morrow.sidebar.running')} />
                      ) : null}
                      {session.meta !== undefined ? (
                        <span className="sb-session-time mo-mono">{metaLabel(session.meta)}</span>
                      ) : null}
                    </button>
                    )}
                    {session.archived === true ? (
                      // 已归档：给一个不可点的标记，而不是再画一个能点的按钮
                      // ——那个按钮点了也不会有任何变化。
                      <span className="sb-session-archived mo-mono" title={ui('morrow.sidebar.archivedTitle')}>
                        {ui('morrow.sidebar.archived')}
                      </span>
                    ) : (
                      <button
                        type="button"
                        className="sb-session-archive"
                        title={ui('morrow.sidebar.archiveTitle')}
                        aria-label={ui('morrow.sidebar.archiveAria', { v1: session.title })}
                        onClick={() => {
                          onArchive(session.id);
                        }}
                      >
                        {ui('morrow.sidebar.archive')}
                      </button>
                    )}
                    {confirmingId === session.id ? (
                      <>
                        <button
                          type="button"
                          className="sb-session-delete is-confirming"
                          title={ui('morrow.sidebar.deleteConfirmTitle')}
                          onClick={() => {
                            setConfirmingId(null);
                            onDelete(session.id);
                          }}
                        >
                          {ui('morrow.sidebar.deleteConfirm')}
                        </button>
                        <button
                          type="button"
                          className="sb-session-delete is-cancel"
                          title={ui('morrow.sidebar.cancel')}
                          onClick={() => {
                            setConfirmingId(null);
                          }}
                        >
                          {ui('morrow.sidebar.cancel')}
                        </button>
                      </>
                    ) : (
                      <button
                        type="button"
                        className="sb-session-delete"
                        title={ui('morrow.sidebar.deleteTitle')}
                        aria-label={ui('morrow.sidebar.deleteAria', { v1: session.title })}
                        onClick={() => {
                          setConfirmingId(session.id);
                        }}
                      >
                        {ui('morrow.sidebar.delete')}
                      </button>
                    )}
                  </li>
                ))}
              </ul>
            </section>
          ))
        )}
      </nav>

      <footer className="sb-foot">
        <button type="button" className="sb-foot-row" onClick={onOpenSettings}>
          <SettingsIcon />
          <span className="sb-foot-label">{ui('morrow.sidebar.settings')}</span>
          <span className={['sb-foot-conn', model.status === 'live' ? 'is-on' : 'is-off'].join(' ')}>
            <span className="sb-conn-dot" aria-hidden="true" />
            {model.status === 'live' ? ui('morrow.sidebar.connected') : ui('morrow.sidebar.disconnected')}
          </span>
          {/* 版本号只在真读到 /healthz 时出现：#/ 那边读的是同一条应答，
              写死一个 0.1.0 会让同一台机器出现两个版本。 */}
          {model.version === '' ? null : (
            <span className="sb-foot-version mo-mono" aria-hidden="true">v{model.version}</span>
          )}
        </button>
      </footer>
    </aside>
  );
}
