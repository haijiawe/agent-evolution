// 工作台清单：只是清单。
//
// 两句话必须出现在屏幕上，否则读者会在这里找「启用」：
//   * 提示词正文不在这里发布——GET /api/workbenches 只给出名称、坞、标签与工具范围，
//     正文是模型收到的东西，浏览器拿不到（api/core/protocol.ts:223-228 写明了这份省略）。
//   * 切换在会话头部做，这里是清单不是开关——选中一个包是 POST /api/sessions/{id}/workbench，
//     那是某个会话的事；设置页没有会话，所以这里一个开关都不放。
import type { WorkbenchInfo } from '../../api/core/types';
import { packGlyph } from '../ui/PackGlyph';
import { t as ui, workbenchDescription, workbenchName } from '../../i18n';


export interface PacksListProps {
  packs: readonly WorkbenchInfo[];
  /**
   * 这份清单是谁给的（「当前工作台目录」/「从 GET /api/workbenches 读到的」）。
   * 两个来源的事实不该长得一模一样：一个是调用方已经在会话启动时读好的，一个是这个
   * 进程自己现答的，读者要能分辨。
   */
  source?: string;
  /**
   * Built-ins the product does not expose as new starting points. The list
   * still has to say they exist: hiding them silently would make the catalog
   * look smaller than the server's answer.
   */
  hidden?: readonly string[];
}

/** 工具范围的一行话。单个 "*" 是协议里的「这个构建提供的全部工具」，不能打印成通配符。 */
function toolsText(tools: readonly string[]): string {
  if (tools.length === 1 && tools[0] === '*') return ui("dyn.a3ebf739e0");
  if (tools.length === 0) return ui("dyn.f1b46a8c5d");
  return ui("dyn.8372027df4", { v1: String(tools.length), v2: tools.join('、') });
}

function namesText(values: readonly string[]): string {
  return values.length === 0 ? ui("dyn.72077749f7") : values.join('、');
}

function PackCard({ pack }: { pack: WorkbenchInfo }) {
  return (
    <article className="settings-card" data-testid="settings-pack" data-slug={pack.slug}>
      <div className="settings-card-title">
        <span aria-hidden="true">{packGlyph(pack)}</span>
        <span data-testid="settings-pack-name">
          {pack.builtin ? workbenchName(pack.slug, pack.name) : pack.name}
        </span>
        <span
          className={pack.builtin ? 'settings-badge' : 'settings-badge settings-badge-accent'}
          data-testid="settings-pack-kind"
        >
          {pack.builtin ? ui("ui.09ceea7644") : ui("ui.c493338e8c")}
        </span>
      </div>
      <p className="settings-card-text">
        {pack.description === ''
          ? ui("dyn.db54a9f303")
          : pack.builtin
            ? workbenchDescription(pack.slug, pack.description)
            : pack.description}
      </p>
      <p className="settings-pack-facts">
        <span>
          slug <code className="settings-pack-code">{pack.slug}</code>
        </span>
        <span>{ui('ui.b3a44a668a')}{pack.dock === '' ? ui("dyn.f1b46a8c5d") : pack.dock}</span>
        <span>{ui('ui.ae0a7afece')}{pack.tabs.length === 0 ? ui("dyn.72077749f7") : pack.tabs.join('、')}</span>
      </p>
      <p className="settings-pack-facts">
        <span>{ui('ui.a72ef18d9a')}{toolsText(pack.tools)}</span>
      </p>
      <p className="settings-pack-facts">
        <span>{ui('ui.c5a804b2c0')}{namesText(pack.deny)}</span>
      </p>
    </article>
  );
}

export function PacksList({ packs, source, hidden = [] }: PacksListProps) {
  const sourceNote =
    source === undefined ? null : (
      <p className="settings-note" data-testid="settings-packs-source">{ui('ui.64b3b59a15')}{source}。
      </p>
    );
  const hiddenNote = hidden.length === 0 ? null : (
    <p className="settings-note" data-testid="settings-packs-hidden">
      {ui('settings.workbenches.hidden', {
        v1: String(hidden.length),
        v2: hidden.join('、'),
      })}
    </p>
  );
  if (packs.length === 0) {
    // 「还没读到清单」只说一个事实：手上这份是空的。没传清单、传了个空数组、请求
    // 还没回来，都落到这里——这三种情况下页面都不该摆出一副「服务器上一个包都没有」的
    // 断言，那是在替别人说话。
    return (
      <div>
        {sourceNote}
        {hiddenNote}
        <p className="settings-note" data-testid="settings-packs-empty">{ui('ui.0dbe9a2fc8')}</p>
      </div>
    );
  }
  const builtin = packs.filter((pack) => pack.builtin);
  const custom = packs.filter((pack) => !pack.builtin);
  return (
    <div className="settings-packs" data-testid="settings-packs">
      {sourceNote}
      {hiddenNote}
      <div className="settings-group-title">{ui('ui.25a2334f16')}{builtin.length}{ui('ui.21c203e47d')}</div>
      {builtin.length === 0 ? (
        <p className="settings-note">{ui('ui.c4a112a07f')}</p>
      ) : (
        <div className="settings-cards">
          {builtin.map((pack) => (
            <PackCard key={pack.slug} pack={pack} />
          ))}
        </div>
      )}
      <div className="settings-group-title">{ui('ui.a195d3e036')}{custom.length}{ui('ui.21c203e47d')}</div>
      {custom.length === 0 ? (
        <p className="settings-note">{ui('ui.37e68ac1ea')}</p>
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
