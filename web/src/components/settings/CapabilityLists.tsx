// 技能与专家清单：只读。
//
// 数据来自 GET /api/capabilities（api/capabilities.ts 的 parseReport），那一份报告
// 已经替我们做了防御式解码：认不出的条目直接丢掉，active 只有显式 true 才算提供。
//
// 三种状态分开画，这是这个文件最重要的部分：
//   * 读取中 — 请求还没回来；
//   * 读不到 — 请求失败了，给消息和重试按钮，绝不当成「没有」；
//   * 读到了但没有记录 — 才说「未记录」。
import type { CapabilityEntry, CapabilityReport } from '../../api/capabilities';

export interface CapabilityListsProps {
  report: CapabilityReport | null;
  loading: boolean;
  error: string | null;
  onRetry: () => void;
}

function EntryList({ entries }: { entries: readonly CapabilityEntry[] }) {
  if (entries.length === 0) {
    return <p className="settings-note">未记录：报告里这一组是空的。</p>;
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
            {entry.active ? '已提供' : '未提供'}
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
      <p className="settings-note" data-testid="settings-capabilities-loading">
        读取中…
      </p>
    );
  }
  if (report === null) {
    return (
      <div className="settings-readonly" role="alert" data-testid="settings-capabilities-error">
        <p className="settings-note">读不到能力报告：{error ?? '原因未知'}</p>
        <div>
          <button type="button" className="button" data-testid="settings-capabilities-retry" onClick={onRetry}>
            重试
          </button>
        </div>
      </div>
    );
  }
  return (
    <div className="settings-lists" data-testid="settings-capabilities">
      <section className="settings-list-group" data-testid="settings-skills">
        <h3>技能</h3>
        <EntryList entries={report.skills} />
      </section>
      <section className="settings-list-group" data-testid="settings-experts">
        <h3>专家</h3>
        <EntryList entries={report.experts} />
      </section>
      <section className="settings-list-group" data-testid="settings-teams">
        <h3>团队</h3>
        <EntryList entries={report.teams} />
      </section>
      {error === null ? null : (
        <p className="settings-note" role="status">
          刷新失败，下面仍是上一次读到的报告：{error}
        </p>
      )}
    </div>
  );
}
