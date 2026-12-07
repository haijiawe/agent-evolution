// 技能与专家清单：只读。
//
// 数据来自 GET /api/control/capabilities.ts（api/control/capabilities.ts 的 parseReport），那一份报告
// 已经替我们做了防御式解码：认不出的条目直接丢掉，active 只有显式 true 才算提供。
//
// 三种状态分开画，这是这个文件最重要的部分：
//   * 读取中 — 请求还没回来；
//   * 读不到 — 请求失败了，给消息和重试按钮，绝不当成「没有」；
//   * 读到了但没有记录 — 才说「未记录」。
import type { CapabilityEntry, CapabilityReport } from '../../api/control/capabilities';
import { t as ui } from '../../i18n';


export interface CapabilityListsProps {
  report: CapabilityReport | null;
  loading: boolean;
  error: string | null;
  onRetry: () => void;
}

function EntryList({ entries }: { entries: readonly CapabilityEntry[] }) {
  if (entries.length === 0) {
    return (
      <span
        className="settings-badge"
        data-testid="settings-capability-empty"
        title={ui('ui.2ea57272c2')}
      >
        {ui('dyn.f1b46a8c5d')}
      </span>
    );
  }
  return (
    <ul className="settings-list">
      {entries.map((entry) => (
        <li key={entry.name} className="settings-list-item" data-testid="settings-capability-entry">
          <code className="settings-pack-code">{entry.name}</code>
          <span
            className={entry.active ? 'settings-badge settings-badge-accent' : 'settings-badge'}
            data-active={entry.active}
          >
            {entry.active ? ui("dyn.df657e950a") : ui("dyn.071fb244ea")}
          </span>
          {entry.detail === '' ? null : <span className="settings-list-detail">{entry.detail}</span>}
        </li>
      ))}
    </ul>
  );
}

export function CapabilityLists({ report, loading, error, onRetry }: CapabilityListsProps) {
  if (loading && report === null) {
    return (
      <p className="settings-note" data-testid="settings-capabilities-loading">{ui('ui.f950213ab7')}</p>
    );
  }
  if (report === null) {
    return (
      <div className="settings-readonly" role="alert" data-testid="settings-capabilities-error">
        <p className="settings-note">{ui('ui.decfa89a44')}{error ?? ui("dyn.1a3f23c84b")}</p>
        <div>
          <button type="button" className="button" data-testid="settings-capabilities-retry" onClick={onRetry}>{ui('ui.e2d53a6d3a')}</button>
        </div>
      </div>
    );
  }
  return (
    <div className="settings-lists" data-testid="settings-capabilities">
      <section className="settings-list-group" data-testid="settings-skills">
        <h3>{ui('ui.53da139b6a')}</h3>
        <EntryList entries={report.skills} />
      </section>
      <section className="settings-list-group" data-testid="settings-experts">
        <h3>{ui('ui.87c5b89d74')}</h3>
        <EntryList entries={report.experts} />
      </section>
      <section className="settings-list-group" data-testid="settings-teams">
        <h3>{ui('ui.21d7042ff0')}</h3>
        <EntryList entries={report.teams} />
      </section>
      {error === null ? null : (
        <p className="settings-note" role="status">{ui('ui.9f2acf383a')}{error}
        </p>
      )}
    </div>
  );
}
