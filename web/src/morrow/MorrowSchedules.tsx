// Derived from youyuwangzi0001/Morrow@1cc508d (MIT). See ./LICENSE.
//
// 定时任务面板（搬自 Morrow 的 features/schedules.tsx）。
// 数据来自 GET /api/schedules —— 读的是 <dataDir>/schedule/tasks.json。
//
// 四条规矩：
//   1. 空列表不是错误：没排过任务是一个事实。
//   2. nextMs 为 null 是「这条规则没有下一次」，不是「未知」，也不是失败。
//   3. 诊断是人话，只显示不解析。
//   4. 服务端只管理不触发：这个面板不提供「立即运行」按钮，因为那需要一条
//      会开启一轮对话的 POST —— 本单不做，所以不做假按钮。
import type { JSX, ReactNode } from 'react';
import type { MorrowSchedule } from './types';
import { t as ui } from '../i18n';

export interface MorrowSchedulesProps {
  schedules: readonly MorrowSchedule[];
  /**
   * Registry-level diagnostics from `GET /api/schedules`. They belong to the
   * whole file, not to one row, so they get one note above the list instead of
   * being copied onto every task.
   */
  diagnostics?: readonly string[];
  /**
   * Optional create/delete controls. The preview shell leaves these absent and
   * stays read-only; the production utility panel passes them. Keeping one
   * component means a row fix lands in both, while the write surface is still
   * an explicit prop rather than a mode guessed from the environment.
   */
  toolbar?: ReactNode;
  rowActions?: (task: MorrowSchedule) => ReactNode;
  onClose: () => void;
}

function formatWhen(ms: number | null): string {
  if (ms === null) return ui('不再触发');
  if (ms <= 0) return '—';
  const date = new Date(ms);
  const pad = (n: number): string => String(n).padStart(2, '0');
  return (
    String(date.getFullYear()) +
    '-' +
    pad(date.getMonth() + 1) +
    '-' +
    pad(date.getDate()) +
    ' ' +
    pad(date.getHours()) +
    ':' +
    pad(date.getMinutes())
  );
}

export function MorrowSchedules({
  schedules,
  diagnostics = [],
  toolbar,
  rowActions,
  onClose,
}: MorrowSchedulesProps): JSX.Element {
  return (
    <section className="mo-canvas-track" aria-label={ui('定时任务')}>
      <header className="mo-canvas-head">
        <span className="mo-canvas-title mo-truncate">{ui('定时任务')}</span>
        <span className="mo-spacer" />
        <button type="button" className="mo-canvas-close" onClick={onClose} title={ui('收起')}>
          {ui('收起')}
        </button>
      </header>
      <div className="mo-canvas-body">
        {diagnostics.length === 0 ? null : (
          <div className="mo-sched-registry-note" role="status">
            {diagnostics.map((line, index) => (
              <p key={`${index}-${line}`} className="mo-sched-note">
                {line}
              </p>
            ))}
          </div>
        )}
        {toolbar}
        {schedules.length === 0 ? (
          <div className="mo-canvas-empty">
            <p className="mo-canvas-empty-title">{ui('还没有定时任务')}</p>
            <p className="mo-canvas-empty-hint">
              {toolbar === undefined
                ? ui('用 hearth schedule add 排一条；这里显示的是它写下的注册表。')
                : ui('用上面的表单排一条；它写进注册表，触发器仍由 hearth schedule run 负责。')}
            </p>
          </div>
        ) : (
          <ul className="mo-sched-list">
            {schedules.map((task) => (
              <li key={task.id} className="mo-sched">
                <span className="mo-sched-prompt mo-truncate">{task.prompt}</span>
                <span className="mo-sched-rule mo-mono mo-truncate" title={task.rule}>
                  {task.rule}
                </span>
                <span className="mo-sched-next mo-mono">
                  {ui('下一次 {v1}', { v1: formatWhen(task.nextMs) })}
                </span>
                <span className="mo-sched-runs mo-mono">{ui('已跑 {v1} 次', { v1: String(task.runs) })}</span>
                {rowActions === undefined ? null : (
                  <span className="mo-sched-actions">{rowActions(task)}</span>
                )}
                {task.diagnostics.length === 0 ? null : (
                  <span className="mo-sched-note">{task.diagnostics.join('；')}</span>
                )}
              </li>
            ))}
          </ul>
        )}
      </div>
    </section>
  );
}
