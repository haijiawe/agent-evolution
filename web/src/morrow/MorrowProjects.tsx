// 项目面板。Morrow 的项目是一个一等面板（features/projects.tsx），不是一个会话
// 分组标签：它的提示词是「项目：长期说明、资料与项目内对话」。Hearth 没有项目存储，
// 所以这里的「项目」是**推导出来的**：一个工作区，加上已经挂在它下面的会话。
//
// 三条规矩：
//   1. **只读。** 没有新建/改名/删除/保存入口 —— 没有地方可以写，一个点了没反应的
//      「保存项目」按钮比不画它更糟。这个面板只回答「这台机器上已经有什么」。
//   2. **空工作区不丢。** workspace 为空的会话归到「未知工作区」一组。丢掉它等于
//      让界面比 GET /api/sessions 少一行事实。
//   3. **列不出文件就说一句话。** 文件来自 api/workbench 的 listDir（现成的客户端方法，
//      它本来就接受一个相对路径）；读失败时写一句人话，绝不画一棵假树。
//      文件那一节是一棵可展开的树（MorrowFileTree）：目录点开才读那一层，缩进表达层级，
//      某一层读失败只标那一行 —— 原来的做法是列根目录一层、封顶 40 项。
//
// 为什么自己读一次 GET /api/sessions，而不是用 props 里的 model.sessions：
// NavSession 只带 id/title/group，**没有 workspace、turns、updatedAt**，而这三样
// 正是「项目」的全部依据。同一份清单服务端已经返回（SessionSummary），这里读它，
// 不新增路由、不新增客户端方法。
import { useEffect, useMemo, useState } from 'react';
import type { JSX } from 'react';
import { captureToken, HearthClient } from '../api/client';
import type { SessionList, SessionSummary } from '../api/protocol';
import { listDir, type DirListing } from '../api/workbench';
import { MorrowFileTree } from './MorrowFileTree';
import { relativeTime, workspaceLabel } from './hearthAdapter';
import type { MorrowShellModel } from './types';
import './morrow-projects.css';

/** 没有 workspace 的会话归到这一组，用一句人话，而不是一个空串。 */
const UNKNOWN_WORKSPACE = '未知工作区';

/** 一个项目 = 一个工作区 + 落在它里面的会话（按最近更新倒序）。 */
interface ProjectGroup {
  /** 归一化后的工作区标识；空串代表「没有工作区」那一组。 */
  key: string;
  /** 显示名：workspace 的最后一段（workspaceLabel），未知组用一句人话。 */
  label: string;
  /** 原样的工作区路径，给 title 与详情用；未知组是空串。 */
  workspace: string;
  sessions: SessionSummary[];
  /** 最后活动时间（毫秒）；0 表示这组会话都没有时间戳。 */
  updatedAt: number;
  /** 这组会话一共跑了多少轮。 */
  turns: number;
}

function stamp(session: SessionSummary): number {
  const value = session.updatedAt;
  return typeof value === 'number' && Number.isFinite(value) ? value : 0;
}

/**
 * 工作区标识：只关心「是不是同一个目录」，不关心怎么写。
 *
 * Windows 上 `D:\work\a` 与 `d:/work/a` 是同一个工作区，分成两个项目就是撒谎；
 * 末尾的分隔符同理。显示名不从这里取（归一化会吃掉大小写），它只做分组键。
 */
// 扩展长度前缀是四个固定字符。写成正则要连过字符串转义和正则转义两层，第一次就
// 多剥了两层（测试当场抓到）；四个字符的固定前缀，切片比正则更难写错。
const WIN_PREFIX = String.fromCharCode(92, 92, 63, 92); // the Windows extended-length prefix

function workspaceKey(workspace: unknown): string {
  const raw = typeof workspace === 'string' ? workspace.trim() : '';
  // Windows 的扩展长度前缀 `\\?\` 是同一台机器上同一个目录的另一种写法：服务端
  // 有的行带它、有的不带，不剥掉就会把同一个工作区拆成两个项目（真机上实测到：
  // hearth-master 出现了两次，一边 1 个会话、一边 4 个）。`workspaceLabel` 早就
  // 在剥它，这里必须用同一条规则，否则标题一样、分组却不同。
  const unprefixed = raw.startsWith(WIN_PREFIX) ? raw.slice(WIN_PREFIX.length) : raw;
  const trimmed = unprefixed.replace(/[\\/]+$/, '');
  if (trimmed === '') return '';
  return trimmed.replace(/\\/g, '/').toLowerCase();
}

/** 会话清单 → 项目清单。同样的输入永远得到同样的顺序，测试因此不需要 DOM 布局。 */
function groupProjects(sessions: readonly SessionSummary[]): ProjectGroup[] {
  const buckets = new Map<string, SessionSummary[]>();
  for (const session of sessions) {
    const key = workspaceKey(session.workspace);
    const bucket = buckets.get(key);
    if (bucket === undefined) buckets.set(key, [session]);
    else bucket.push(session);
  }
  const groups: ProjectGroup[] = [];
  for (const [key, bucket] of buckets) {
    const sorted = [...bucket].sort((a, b) => stamp(b) - stamp(a));
    const newest = sorted[0];
    const original = typeof newest?.workspace === 'string' ? newest.workspace.trim() : '';
    groups.push({
      key,
      label: key === '' ? UNKNOWN_WORKSPACE : workspaceLabel(original),
      workspace: key === '' ? '' : original,
      sessions: sorted,
      updatedAt: newest === undefined ? 0 : stamp(newest),
      turns: sorted.reduce((sum, s) => sum + (typeof s.turns === 'number' ? s.turns : 0), 0),
    });
  }
  // 最近动过的项目排前面：面板的第一行应当是现在最可能要打开的那一个。
  groups.sort((a, b) => b.updatedAt - a.updatedAt);
  return groups;
}

/** 会话标题：服务端没折出标题时退回 id，不画空白，也不编一个标签。 */
function sessionTitle(session: SessionSummary): string {
  const title = typeof session.title === 'string' ? session.title.trim() : '';
  return title === '' ? session.id : title;
}

function when(ms: number): string {
  return ms <= 0 ? '—' : relativeTime(ms);
}

/** 缺省数据源：与会话界面同一个规矩 —— 用页面的 token 现建一个客户端。 */
let sharedClient: HearthClient | null = null;
function defaultSource(): Promise<SessionList> {
  sharedClient ??= new HearthClient({ token: captureToken() });
  return sharedClient.listSessions();
}

/** 缺省数据源：listDir 的签名本来就是 (会话, 相对路径)，树要什么给什么。 */
const defaultListFiles = listDir;

export interface MorrowProjectsProps {
  /** 外壳给的模型：只用来预选（当前会话所在的工作区），不当作项目数据源。 */
  model: MorrowShellModel;
  onClose: () => void;
  /**
   * 读会话清单。生产走 GET /api/sessions；测试注入假数据。
   * 面板不自己找数据源，和 MorrowConnectors 的做法一致。
   */
  source?: () => Promise<SessionList>;
  /**
   * 列一个会话工作区里的一层目录（path 为空串是根目录）。树只给一个路径、只要那一层，
   * 所以这里必须带上 path：少了它，展开任何一个目录都会拿到根目录的内容。
   */
  listFiles?: (sessionId: string, path: string) => Promise<DirListing>;
}

export function MorrowProjects({
  model,
  onClose,
  source,
  listFiles,
}: MorrowProjectsProps): JSX.Element {
  const [page, setPage] = useState<SessionList | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    const read = source ?? defaultSource;
    read().then(
      (value) => {
        if (!live) return;
        setPage(value);
        setError(null);
      },
      (failure: unknown) => {
        if (!live) return;
        // 读失败时**不画一份空的项目清单**：空清单说的是「这里没有项目」，
        // 而这里的事实是「没读到」。两件事压成同一张画面就是撒谎。
        setPage(null);
        setError(failure instanceof Error ? failure.message : '读取会话清单失败。');
      },
    );
    return () => {
      live = false;
    };
  }, [source]);

  const groups = useMemo(() => groupProjects(page?.sessions ?? []), [page]);

  // 预选：先看当前会话落在哪个项目里，其次第一个。之后的选择归读者，handleSelect 覆盖它。
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const selected = useMemo(() => {
    if (selectedKey !== null) {
      const hit = groups.find((group) => group.key === selectedKey);
      if (hit !== undefined) return hit;
    }
    const withActive = groups.find((group) =>
      group.sessions.some((session) => session.id === model.activeSessionId),
    );
    return withActive ?? groups[0] ?? null;
  }, [groups, selectedKey, model.activeSessionId]);

  // 文件：用这个项目里最新的那条会话去读工作区（工作区属于会话，不属于项目）。
  // 树的加载、展开与失败处理都在 MorrowFileTree 里：换项目时它按 sessionId 重新开始，
  // 上一个工作区迟到的响应不会画到这一个项目上（代次检查在组件内部）。
  const newestSessionId = selected?.sessions[0]?.id ?? null;
  const files = listFiles ?? defaultListFiles;

  return (
    <section className="mo-canvas-track" aria-label="项目">
      <header className="mo-canvas-head">
        <span className="mo-canvas-title mo-truncate">项目</span>
        <span className="mo-spacer" />
        {page === null ? null : (
          <span className="mo-proj-count mo-mono" title="项目数">
            {groups.length}
          </span>
        )}
        <button type="button" className="mo-canvas-close" onClick={onClose} title="收起">
          收起
        </button>
      </header>
      <div className="mo-canvas-body">
        {error !== null ? (
          <div className="mo-proj-error" role="status">
            <p className="mo-proj-error-title">读不到会话清单</p>
            <p className="mo-proj-error-body">{error}</p>
            <p className="mo-proj-note">
              这不代表这里没有项目 —— 只是这次没读到。刷新页面会重新读一次。
            </p>
          </div>
        ) : page === null ? (
          <p className="mo-proj-note">正在读取会话清单…</p>
        ) : groups.length === 0 ? (
          <div className="mo-canvas-empty">
            <p className="mo-canvas-empty-title">还没有项目</p>
            <p className="mo-canvas-empty-hint">
              项目是从会话的工作区推出来的：有会话，才有项目。
            </p>
          </div>
        ) : (
          <div className="mo-proj-split">
            <ul className="mo-proj-list" aria-label="项目清单">
              {groups.map((group) => (
                <li key={group.key === '' ? '::unknown' : group.key}>
                  <button
                    type="button"
                    className={
                      'mo-proj-item' + (selected !== null && selected.key === group.key ? ' is-active' : '')
                    }
                    aria-pressed={selected !== null && selected.key === group.key}
                    title={group.workspace === '' ? UNKNOWN_WORKSPACE : group.workspace}
                    onClick={() => setSelectedKey(group.key)}
                  >
                    <span className="mo-proj-name mo-truncate">{group.label}</span>
                    <span className="mo-proj-item-meta mo-mono">{group.sessions.length} 个会话</span>
                  </button>
                </li>
              ))}
            </ul>
            {selected === null ? null : (
              <div className="mo-proj-detail">
                <h3 className="mo-proj-title mo-truncate" title={selected.workspace}>
                  {selected.label}
                </h3>
                <p className="mo-proj-path mo-mono" title={selected.workspace}>
                  {selected.workspace === '' ? '这些会话没有记录工作区' : selected.workspace}
                </p>
                <p className="mo-proj-meta mo-mono">
                  {selected.sessions.length} 个会话 · 合计 {selected.turns} 轮 · 最近{' '}
                  {when(selected.updatedAt)}
                </p>

                <h4 className="mo-proj-sub">会话</h4>
                <ul className="mo-proj-sessions">
                  {selected.sessions.map((session) => (
                    <li
                      key={session.id}
                      className={'mo-proj-session' + (session.archived === true ? ' is-archived' : '')}
                    >
                      <span className="mo-proj-session-title mo-truncate" title={sessionTitle(session)}>
                        {sessionTitle(session)}
                      </span>
                      <span className="mo-proj-session-turns mo-mono">
                        {typeof session.turns === 'number' ? session.turns : 0} 轮
                      </span>
                      <span className="mo-proj-session-when mo-mono">{when(stamp(session))}</span>
                    </li>
                  ))}
                </ul>

                <h4 className="mo-proj-sub">文件</h4>
                {newestSessionId === null ? null : (
                  <MorrowFileTree sessionId={newestSessionId} listFiles={files} />
                )}

                <p className="mo-proj-note">
                  项目是从会话的工作区推出来的，不是存下来的：这个面板只读，没有新建、改名或删除。
                  {page?.nextCursor === undefined ? '' : '会话清单还有下一页，这里只读第一页。'}
                </p>
              </div>
            )}
          </div>
        )}
      </div>
    </section>
  );
}
