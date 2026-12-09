// Inline execution group for the conversation column.
//
// A turn is one continuous record: the operator's instruction, the tools the
// agent used, and the answer. This component is the "tools" half of that
// record. It deliberately does not open a second execution panel: the log is
// already the source of truth, and a reader should not have to cross-reference
// a dashboard to understand the message in front of them.
//
// The compact line is a summary; the body is the same ToolCard the rest of the
// transcript uses, only flattened into rows (no card inside card). A failed
// group and the newest group of the live turn open themselves because that is
// the state a reader must not miss.
import { memo, useMemo, useState } from 'react';
import type { ProcessEntry } from '../../state/transcript/chatEntries';
import type { Row, ToolRow } from '../../state/transcript/rows';
import type { ProcessDetail } from '../../state/preferences/preferences';
import { ToolCard, toolLabel } from './ToolCard';
import { TranscriptRow } from './TranscriptRow';
import { t as ui } from '../../i18n';

function formatDuration(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return '';
  if (ms < 1000) return `${String(Math.round(ms))}ms`;
  return `${(ms / 1000).toFixed(ms < 10_000 ? 1 : 0)}s`;
}

function isTool(row: Row): row is ToolRow {
  return row.kind === 'tool';
}

function failedTool(row: ToolRow): boolean {
  return row.ok === false || row.errorCode !== undefined;
}

/**
 * A short human summary of the group.
 *
 * Repeated tools are counted instead of repeated: "运行命令 ×3" is easier to
 * scan than three identical labels. The full set stays in the expanded body.
 */
function summaryOf(tools: readonly ToolRow[]): string {
  const counts = new Map<string, number>();
  for (const row of tools) {
    const label = toolLabel(row.tool);
    counts.set(label, (counts.get(label) ?? 0) + 1);
  }
  const ranked = [...counts.entries()]
    .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0], 'zh-Hans-CN'));
  const parts = ranked.slice(0, 3).map(([label, count]) => (count > 1 ? `${label} ×${String(count)}` : label));
  const rest = ranked.length - parts.length;
  return rest > 0 ? `${parts.join('、')} 等 ${String(rest)} 项` : parts.join('、');
}

export interface ChatProcessGroupProps {
  entry: ProcessEntry;
  detail: ProcessDetail;
}

export const ChatProcessGroup = memo(function ChatProcessGroup({ entry, detail }: ChatProcessGroupProps) {
  const tools = useMemo(() => entry.rows.filter(isTool), [entry.rows]);
  const otherRows = useMemo(() => entry.rows.filter((row) => row.kind !== 'tool'), [entry.rows]);
  const failed = tools.some(failedTool);
  const running = entry.running || tools.some((row) => !row.done);
  const measured = tools.reduce((sum, row) => sum + (row.durationMs ?? 0), 0);
  const duration = measured > 0 ? formatDuration(measured) : '';
  // 每步耗时是一份真实的账：0ms 的工具也在轴上留一个最小刻度，读者能看出
  // 「这一组很密」而不是「这一组没有数据」。只取最近 24 步，摘要行不放图表库。
  const spark = tools.slice(-24);
  const peak = Math.max(1, ...spark.map((row) => row.durationMs ?? 0));
  // A finished group starts folded so a long session stays scannable. The
  // current turn's newest process group and any failure start open: those are
  // the rows a reader is already looking for, without unfolding every earlier
  // group in a long turn.
  const [chosen, setChosen] = useState<boolean | null>(null);
  const open = chosen ?? (failed || (entry.running && entry.last));
  const state = failed
    ? { key: 'execution.state.error', className: 'run-group-state-bad', dot: 'run-group-dot-bad' }
    : running
      ? { key: 'execution.state.running', className: 'run-group-state-busy', dot: 'run-group-dot-busy' }
      : { key: 'execution.state.ok', className: 'run-group-state-good', dot: 'run-group-dot-good' };

  return (
    <section className={`run-group${failed ? ' run-group-failed' : ''}`} data-step-process data-testid="run-group">
      <div className="run-group-head-wrap">
        <button
          type="button"
          className="run-group-head"
          aria-expanded={open}
          aria-label={ui('ui.842cce9148')}
          onClick={() => {
            setChosen(!open);
          }}
        >
          <span className="run-group-caret" aria-hidden="true">{open ? '▾' : '▸'}</span>
          <span className={`run-group-dot ${state.dot}`} aria-hidden="true" />
          <span className="run-group-summary">{summaryOf(tools)}</span>
          <span className="run-group-meta">
            {tools.length > 0 && `${String(tools.length)} ${ui('execution.unit.steps')}`}
            {duration !== '' && ` · ${duration}`}
          </span>
          {spark.length > 1 && (
            <span className="run-group-spark" aria-hidden="true">
              {spark.map((row, index) => (
                <i
                  key={`${String(index)}:${row.key}`}
                  style={{ height: `${String(Math.max(2, Math.round(((row.durationMs ?? 0) / peak) * 12)))}px` }}
                />
              ))}
            </span>
          )}
          <span className={`run-group-state ${state.className}`}>{ui(state.key)}</span>
        </button>
      </div>

      <div className="run-group-body" data-step-process-body data-step-process-content>
        {tools.map((row) => (
          <div className="row row-tool" key={row.key}>
            <ToolCard row={row} detail={detail} />
          </div>
        ))}
        {otherRows.map((row) => (
          <TranscriptRow key={row.key} row={row} detail={detail} />
        ))}
      </div>
    </section>
  );
});
