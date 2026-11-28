// Derived from youyuwangzi0001/Morrow@1cc508d (MIT). See ./LICENSE.
//
// 左栏（Wave 2）：新建 34px、搜索位 32px 的槽、分组头、会话行 30px、页脚设置行 30px。
// 结构取自 Morrow 的 features/shell.tsx Sidebar，只保留 Hearth 有数据的两组
// （项目 / 临时）——置顶、归档、文件树在 Hearth 没有对应数据，因此不画假控件。
import { useEffect, useRef, useState } from 'react';
import type { JSX, RefObject } from 'react';
import { FolderIcon, PlusIcon, SearchIcon, SettingsIcon } from './icons';
import type { MorrowShellModel, NavSession } from './types';

export interface MorrowSidebarProps {
  model: MorrowShellModel;
  onNewSession: () => void;
  onOpenSession: (id: string) => void;
  onOpenSettings: () => void;
  /** 本地筛选：输入框的值与回调，由外壳持有状态。 */
  query: string;
  onQueryChange: (next: string) => void;
  searchRef: RefObject<HTMLInputElement | null>;
  /** 工作板数量来自 GET /api/teams，是磁盘上真有的记录数。 */
  boardCount: number;
  onOpenBoards: () => void;
  /** 交付清单数量来自 GET /api/presents。 */
  presentCount: number;
  onOpenPresents: () => void;
  /** 命令面板（Ctrl K）。 */
  onOpenPalette: () => void;
  /** 定时任务数量来自 GET /api/schedules。 */
  scheduleCount: number;
  onOpenSchedules: () => void;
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
  onNewSession,
  onOpenSession,
  onOpenSettings,
  query,
  onQueryChange,
  searchRef,
  boardCount,
  onOpenBoards,
  presentCount,
  onOpenPresents,
  onOpenPalette,
  scheduleCount,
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
  return (
    <aside className="sidebar" aria-label="会话列表">
      <button type="button" className="sb-new" onClick={onNewSession}>
        <PlusIcon />
        <span className="sb-new-label">新建对话</span>
        <span className="sb-new-kbd mo-mono" aria-hidden="true">
          Ctrl N
        </span>
      </button>

      {/* Morrow 这里是「搜索或运行命令」按钮。Hearth 一度并排画了两个控件：一个开
          命令面板的按钮、一个只筛标题的输入框。同一行、同一视觉、两件事，所以合成一个：
          左边图标按钮开面板（发现路径），中间输入框筛标题，右侧仍是 Ctrl K 的提示。
          Ctrl K 本身由外壳的 keydown 管，不依赖这里的焦点。 */}
      <div className="sb-search">
        <button
          type="button"
          className="sb-palette-trigger"
          onClick={onOpenPalette}
          title="打开命令面板（Ctrl K）"
          aria-label="打开命令面板"
        >
          <SearchIcon />
        </button>
        <input
          ref={searchRef}
          className="sb-search-input"
          type="search"
          value={query}
          placeholder="搜索或筛选会话"
          aria-label="搜索或筛选会话标题"
          onChange={(event) => onQueryChange(event.target.value)}
        />
        <span className="sb-search-kbd mo-mono" aria-hidden="true">
          Ctrl K
        </span>
      </div>

      <button
        type="button"
        className="sb-projects"
        onClick={onOpenBoards}
        title="团队工作板：hearth team run 留下的记录"
      >
        <FolderIcon />
        <span className="sb-projects-label">团队</span>
        <span className="sb-projects-hint mo-mono" aria-hidden="true">
          {boardCount === 0 ? '没跑过' : String(boardCount) + ' 块'}
        </span>
      </button>

      <button
        type="button"
        className="sb-projects"
        onClick={onOpenPresents}
        title="交付清单：模型用 present 交给你的文件"
      >
        <FolderIcon />
        <span className="sb-projects-label">交付</span>
        <span className="sb-projects-hint mo-mono" aria-hidden="true">
          {presentCount === 0 ? '没有' : String(presentCount) + ' 个'}
        </span>
      </button>

      <button
        type="button"
        className="sb-projects"
        onClick={onOpenSchedules}
        title="定时任务：到点自动开始一件事"
      >
        <FolderIcon />
        <span className="sb-projects-label">定时任务</span>
        <span className="sb-projects-hint mo-mono" aria-hidden="true">
          {scheduleCount === 0 ? '没有' : String(scheduleCount) + ' 条'}
        </span>
      </button>

      <nav className="sb-nav" aria-label="会话">
        {groups.length === 0 ? (
          <div className="sb-empty">
            <p className="sb-empty-title">还没有会话</p>
            <p className="sb-empty-hint">从这个壳开始。</p>
          </div>
        ) : (
          groups.map((group) => (
            <section key={group.label} className="sb-group" aria-label={group.label + '的会话'}>
              <h2 className="sb-group-head">{group.label}</h2>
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
                        aria-label={'改名：' + session.title}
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
                      title={session.title + '（双击改名）'}
                      onClick={() => {
                        onOpenSession(session.id);
                      }}
                      onDoubleClick={() => {
                        beginRename(session.id, session.title);
                      }}
                    >
                      <span className="sb-session-title mo-truncate">{session.title}</span>
                      {session.attention === true ? (
                        <span className="sb-session-flag is-attention" aria-label="等待确认" />
                      ) : session.running === true ? (
                        <span className="sb-session-flag is-running" aria-label="运行中" />
                      ) : null}
                      {session.meta !== undefined ? (
                        <span className="sb-session-time mo-mono">{session.meta}</span>
                      ) : null}
                    </button>
                    )}
                    {session.archived === true ? (
                      // 已归档：给一个不可点的标记，而不是再画一个能点的按钮
                      // ——那个按钮点了也不会有任何变化。
                      <span className="sb-session-archived mo-mono" title="已归档：不再开始新工作">
                        已归档
                      </span>
                    ) : (
                      <button
                        type="button"
                        className="sb-session-archive"
                        title="归档：声明这个会话不再开始新工作（不删除）"
                        aria-label={'归档 ' + session.title}
                        onClick={() => {
                          onArchive(session.id);
                        }}
                      >
                        归档
                      </button>
                    )}
                    {confirmingId === session.id ? (
                      <>
                        <button
                          type="button"
                          className="sb-session-delete is-confirming"
                          title="再点一次：这条日志会被删除，没有撤销"
                          onClick={() => {
                            setConfirmingId(null);
                            onDelete(session.id);
                          }}
                        >
                          确认删除
                        </button>
                        <button
                          type="button"
                          className="sb-session-delete is-cancel"
                          title="取消"
                          onClick={() => {
                            setConfirmingId(null);
                          }}
                        >
                          取消
                        </button>
                      </>
                    ) : (
                      <button
                        type="button"
                        className="sb-session-delete"
                        title="删除：移除这条会话日志，没有撤销"
                        aria-label={'删除 ' + session.title}
                        onClick={() => {
                          setConfirmingId(session.id);
                        }}
                      >
                        删除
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
          <span className="sb-foot-label">设置</span>
          <span className={['sb-foot-conn', model.status === 'live' ? 'is-on' : 'is-off'].join(' ')}>
            <span className="sb-conn-dot" aria-hidden="true" />
            {model.status === 'live' ? '已连接' : '未连接'}
          </span>
          <span className="sb-foot-version mo-mono" aria-hidden="true">
            v{model.version === '' ? '0.1.0' : model.version}
          </span>
        </button>
      </footer>
    </aside>
  );
}
