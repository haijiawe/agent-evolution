// Derived from youyuwangzi0001/Morrow@1cc508d (MIT). See ./LICENSE.
//
// 连接器面板（只读），搬自 Morrow 的右画布轨道。
// 数据来自 GET /api/capabilities —— 那份快照是进程启动时算好的，一个进程生命周期
// 内不会变（插件在服务器绑定端口之前就加载完了），所以这里只读一次，不轮询。
//
// 四条规矩，前三条直接来自 crates/server/src/capabilities.rs 的模块注释：
//   1. **九组永远画出来，空也画。** 缺一个键和空一个列表对界面是两件事，
//      而后者才是真的：空组的意思是「一个都没有配置」，不是「不支持」。
//      所以每一组空着的时候都说一句话，而不是留一个空 <ul>。
//   2. **active: false 的行是这张表里最有用的一行** —— 那是操作者忘了打开的那个
//      开关。它必须看起来像「装好了但没启用」，不能看起来像一条禁用的残骸。
//   3. 读失败要说出来，而不是画九张空表：那样读者会把「没读到」读成「没配置」。
//   4. 不提供任何开关。这个面板只读；能改变配置的是 hearth 的配置文件和重启。
import { useEffect, useState } from 'react';
import type { JSX } from 'react';
import { captureToken, HearthClient } from '../api/client';
import { parseReport, type CapabilityEntry } from '../api/capabilities';
import './morrow-connectors.css';

/** 九组里的一组：标题、一句「这组是什么」、空着时的一句人话。 */
interface ConnectorGroup {
  key: string;
  title: string;
  detail: string;
  /** 这组没有条目时显示的那句话。空是事实，不是一个要藏起来的角落。 */
  empty: string;
  entries: CapabilityEntry[];
}

interface ConnectorReport {
  mode: string;
  workspace: string;
  model: string;
  groups: ConnectorGroup[];
}

/**
 * 组的顺序与措辞。
 *
 * 顺序固定，不按条目数排序：一个每分钟都在重排的表，读者没法用它对照上一次看到的。
 */
const GROUPS: ReadonlyArray<Omit<ConnectorGroup, 'entries'>> = [
  { key: 'plugins', title: '插件', detail: '装在这台机器上的插件，启没启用都列。', empty: '没有安装任何插件。' },
  { key: 'experts', title: '专家', detail: '名册上的专家。', empty: '名册上还没有专家。' },
  { key: 'teams', title: '团队', detail: '名册上定义的团队。', empty: '名册上还没有团队。' },
  { key: 'bundles', title: '能力包', detail: '从市场装下来的能力包。', empty: '没有装任何能力包。' },
  { key: 'skills', title: '技能', detail: '配置的根目录里找到的技能。', empty: '技能目录里没有技能。' },
  { key: 'mcp', title: 'MCP 服务器', detail: '配置里点名的 MCP 服务器。', empty: '配置里没有 MCP 服务器。' },
  {
    key: 'tools',
    title: '工具',
    detail: '这个构建默认注册的工具；插件或 MCP 加载后才有的工具不在这里。',
    empty: '这个构建没有注册工具。',
  },
  { key: 'routes', title: '路由', detail: '这个进程对外开的 HTTP 表面。', empty: '没有 HTTP 路由。' },
  { key: 'events', title: '事件类型', detail: '这个构建会写的事件类型。', empty: '这个构建不写事件类型。' },
];

function text(value: unknown): string {
  return typeof value === 'string' ? value : '';
}

/** 与 api/capabilities.ts 的 entries() 同规矩：名字为空的行不是一行。 */
function rows(value: unknown): CapabilityEntry[] {
  if (!Array.isArray(value)) return [];
  const out: CapabilityEntry[] = [];
  for (const raw of value) {
    if (typeof raw !== 'object' || raw === null) continue;
    const row = raw as { name?: unknown; detail?: unknown; active?: unknown };
    const name = text(row.name);
    if (name === '') continue;
    out.push({ name, detail: text(row.detail), active: row.active === true });
  }
  return out;
}

/** events 是字符串数组，不是 Entry：它同样是「这一组有什么」，只是没有 active 这一维。 */
function eventRows(value: unknown): CapabilityEntry[] {
  if (!Array.isArray(value)) return [];
  const out: CapabilityEntry[] = [];
  for (const raw of value) {
    const name = text(raw);
    if (name === '') continue;
    out.push({ name, detail: '', active: true });
  }
  return out;
}

/**
 * 解码一份快照。
 *
 * 六组借 api/capabilities.ts 的 parseReport（它已经按同样的规矩做过防御性解码），
 * 另外三组——tools / routes / events——它的类型里没有，所以在这里补。补在这里而不是
 * 改那个模块，是因为「界面读得到什么」不该由界面的数据层决定少画一组。
 */
function decode(value: unknown): ConnectorReport {
  const base = parseReport(value);
  const raw = (typeof value === 'object' && value !== null ? value : {}) as Record<string, unknown>;
  const byKey: Record<string, CapabilityEntry[]> = {
    plugins: base.plugins,
    experts: base.experts,
    teams: base.teams,
    bundles: base.bundles,
    skills: base.skills,
    mcp: base.mcp,
    tools: rows(raw.tools),
    routes: rows(raw.routes),
    events: eventRows(raw.events),
  };
  return {
    mode: base.mode,
    workspace: base.workspace,
    model: base.model,
    groups: GROUPS.map((group) => ({ ...group, entries: byKey[group.key] ?? [] })),
  };
}

/** 缺省数据源：和 hearthAdapter 一样，用页面的 token 现建一个客户端。 */
let sharedClient: HearthClient | null = null;
function defaultSource(): Promise<unknown> {
  sharedClient ??= new HearthClient({ token: captureToken() });
  // 不能走 capabilities()：它按 CapabilityReport 解码，只留下六组，tools /
  // routes / events 会在到达 decode 之前就被丢掉，面板于是永远显示三个 0。
  return sharedClient.capabilitySnapshot();
}

export interface MorrowConnectorsProps {
  /** 读一次快照。由外壳注入，测试直接给一个假的：面板不自己找数据源。 */
  source?: () => Promise<unknown>;
  onClose: () => void;
}

export function MorrowConnectors({ source, onClose }: MorrowConnectorsProps): JSX.Element {
  const [report, setReport] = useState<ConnectorReport | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    const read = source ?? defaultSource;
    read().then(
      (value) => {
        if (!live) return;
        setReport(decode(value));
        setError(null);
      },
      (failure: unknown) => {
        if (!live) return;
        // 失败时**不画九张空表**：空组的意思是「一个都没有配置」，而这里的事实是
        // 「没读到」。两件事在能力面板里正好相反，压成一种画面就是撒谎。
        setReport(null);
        setError(failure instanceof Error ? failure.message : '读取能力快照失败。');
      },
    );
    return () => {
      live = false;
    };
  }, [source]);

  return (
    <section className="mo-canvas-track" aria-label="连接器">
      <header className="mo-canvas-head">
        <span className="mo-canvas-title mo-truncate">连接器</span>
        <span className="mo-spacer" />
        <button type="button" className="mo-canvas-close" onClick={onClose} title="收起">
          收起
        </button>
      </header>
      <div className="mo-canvas-body">
        {error !== null ? (
          <div className="mo-conn-error" role="status">
            <p className="mo-conn-error-title">读不到能力快照</p>
            <p className="mo-conn-error-body">{error}</p>
            <p className="mo-conn-note">
              这不代表什么都没有配置 —— 只是这次没读到。刷新页面会重新读一次。
            </p>
          </div>
        ) : report === null ? (
          <p className="mo-conn-note">正在读取能力快照…</p>
        ) : (
          <>
            <p className="mo-conn-meta mo-mono">
              {report.mode === '' ? '模式未知' : report.mode}
              {report.workspace === '' ? '' : ' · ' + report.workspace}
              {report.model === '' ? '' : ' · ' + report.model}
            </p>
            {report.groups.map((group) => (
              <section key={group.key} className="mo-conn-group" aria-label={group.title}>
                <h3 className="mo-conn-group-title">
                  {group.title}
                  <span className="mo-conn-count mo-mono">{group.entries.length}</span>
                </h3>
                <p className="mo-conn-group-detail">{group.detail}</p>
                {group.entries.length === 0 ? (
                  <p className="mo-conn-empty">{group.empty}</p>
                ) : (
                  <ul className="mo-conn-list">
                    {group.entries.map((entry) => (
                      <li
                        key={group.key + '/' + entry.name}
                        className={'mo-conn-row ' + (entry.active ? 'is-active' : 'is-inactive')}
                      >
                        <span className="mo-conn-dot" aria-hidden="true" />
                        <span className="mo-conn-name mo-truncate">{entry.name}</span>
                        <span className="mo-conn-state mo-mono">
                          {entry.active ? '已启用' : '未启用'}
                        </span>
                        {entry.detail === '' ? null : (
                          <span className="mo-conn-detail mo-truncate" title={entry.detail}>
                            {entry.detail}
                          </span>
                        )}
                      </li>
                    ))}
                  </ul>
                )}
              </section>
            ))}
            <p className="mo-conn-note">
              空着的组表示「一个都没有配置」，不是「不支持」。这个面板只读：要开要关，改配置文件然后重启。
            </p>
          </>
        )}
      </div>
    </section>
  );
}
