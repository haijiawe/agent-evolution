// 工作台清单：只是清单。
//
// 两句话必须出现在屏幕上，否则读者会在这里找「启用」：
//   * 提示词正文不在这里发布——GET /api/workbenches 只给出名称、坞、标签与工具范围，
//     正文是模型收到的东西，浏览器拿不到（api/protocol.ts:223-228 写明了这份省略）。
//   * 切换在会话头部做，这里是清单不是开关——选中一个包是 POST /api/sessions/{id}/workbench，
//     那是某个会话的事；设置页没有会话，所以这里一个开关都不放。
import type { WorkbenchInfo } from '../../api/types';

export interface PacksListProps {
  packs: readonly WorkbenchInfo[];
  /**
   * 这份清单是谁给的（「外面传进来的」/「从 GET /api/workbenches 读到的」）。
   * 两个来源的事实不该长得一模一样：一个是调用方塞进 props 的，一个是这个进程
   * 自己答的，读者要能分辨。
   */
  source?: string;
}

/** 工具范围的一行话。单个 "*" 是协议里的「这个构建提供的全部工具」，不能打印成通配符。 */
function toolsText(tools: readonly string[]): string {
  if (tools.length === 1 && tools[0] === '*') return '全部内置工具（*）';
  if (tools.length === 0) return '未记录';
  return `${String(tools.length)} 个：${tools.join('、')}`;
}

function namesText(values: readonly string[]): string {
  return values.length === 0 ? '无' : values.join('、');
}

function PackCard({ pack }: { pack: WorkbenchInfo }) {
  return (
    <article className="settings-card" data-testid="settings-pack" data-slug={pack.slug}>
      <div className="settings-card-title">
        <span aria-hidden="true">{pack.emoji === '' ? '▫' : pack.emoji}</span>
        <span data-testid="settings-pack-name">{pack.name}</span>
        <span
          className={pack.builtin ? 'settings-badge' : 'settings-badge settings-badge-accent'}
          data-testid="settings-pack-kind"
        >
          {pack.builtin ? '内置' : '自定义'}
        </span>
      </div>
      <p className="settings-card-text">{pack.description === '' ? '未记录描述' : pack.description}</p>
      <p className="settings-pack-facts">
        <span>
          slug <code className="settings-pack-code">{pack.slug}</code>
        </span>
        <span>坞 {pack.dock === '' ? '未记录' : pack.dock}</span>
        <span>标签 {pack.tabs.length === 0 ? '无' : pack.tabs.join('、')}</span>
      </p>
      <p className="settings-pack-facts">
        <span>工具 {toolsText(pack.tools)}</span>
      </p>
      <p className="settings-pack-facts">
        <span>禁止 {namesText(pack.deny)}</span>
      </p>
    </article>
  );
}

export function PacksList({ packs, source }: PacksListProps) {
  const sourceNote =
    source === undefined ? null : (
      <p className="settings-note" data-testid="settings-packs-source">
        来源：{source}。
      </p>
    );
  if (packs.length === 0) {
    // 「还没读到清单」只说一个事实：手上这份是空的。没传清单、传了个空数组、请求
    // 还没回来，都落到这里——这三种情况下页面都不该摆出一副「服务器上一个包都没有」的
    // 断言，那是在替别人说话。
    return (
      <div>
        {sourceNote}
        <p className="settings-note" data-testid="settings-packs-empty">
          还没读到清单。
        </p>
      </div>
    );
  }
  const builtin = packs.filter((pack) => pack.builtin);
  const custom = packs.filter((pack) => !pack.builtin);
  return (
    <div className="settings-packs" data-testid="settings-packs">
      {sourceNote}
      <div className="settings-group-title">内置（随构建发布，{builtin.length} 个）</div>
      {builtin.length === 0 ? (
        <p className="settings-note">这个服务器没有内置工作台。</p>
      ) : (
        <div className="settings-cards">
          {builtin.map((pack) => (
            <PackCard key={pack.slug} pack={pack} />
          ))}
        </div>
      )}
      <div className="settings-group-title">自定义（从工作区读到的，{custom.length} 个）</div>
      {custom.length === 0 ? (
        <p className="settings-note">这个服务器没有自定义工作台。</p>
      ) : (
        <div className="settings-cards">
          {custom.map((pack) => (
            <PackCard key={pack.slug} pack={pack} />
          ))}
        </div>
      )}
    </div>
  );
}
