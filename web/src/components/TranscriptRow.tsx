// One transcript row. These components are memoized on the row object: the row
// projection keeps the object identity of every row that did not change, so a
// streaming append re-renders exactly one row (the one with new text) and the
// virtualizer keeps the height of everything else untouched.
import { memo, useState } from 'react';
import type {
  ApprovalRow,
  AssistantRow,
  CompressedRow,
  ErrorRow,
  EventRow,
  Row,
  SummaryRow,
  ToolRow,
  TurnRow,
  UserRow,
} from '../state/rows';
import type { ProcessDetail } from '../state/preferences';
import { Markdown } from './Markdown';
import { ToolCard } from './ToolCard';
// DSH 聊天切片（MIT，vendor/chat/LICENSE）：呈现组件逐字搬，框架缝由 hearth 的 seats 接。
import { MessageIconActions } from '../vendor/chat/chat/MessageIconActions';
import { CompactionItem } from '../vendor/chat/chat/CompactionItem';
import { ChatAssistantMessage } from './ChatAssistantMessage';
import { t } from './chatSeats';
import { ChatUserMessage } from './ChatUserMessage';

function formatTime(ts: number): string {
  if (ts <= 0) return '';
  const date = new Date(ts);
  const pad = (value: number): string => String(value).padStart(2, '0');
  return `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

function formatJson(value: unknown): string {
  if (value === undefined) return '';
  try {
    return JSON.stringify(value, null, 2);
  } catch {
    return String(value);
  }
}

export const UserRowView = memo(function UserRowView({
  row,
  detail = 'verbose',
}: {
  row: UserRow;
  detail?: ProcessDetail;
}) {
  // 「你 · 12:03:44」是调试用的元信息。DSH 的用户消息只有一个右对齐气泡，
  // 所以只在「详细」档画这一行；附件名是内容不是元信息，任何档位都留着。
  const verbose = detail === 'verbose';
  // 气泡、右对齐与复制动作都由 DSH 的 UserMessageNodeView 画（见 ChatUserMessage）；
  // 「你 + 时间」这一行是调试元信息，只有详细档留，非详细档不重复时间。
  return (
    <div className="row row-user" data-actions-reveal="hover">
      {verbose && (
        <div className="row-meta">
          <span>你</span>
          <span>{formatTime(row.ts)}</span>
          {row.attachments > 0 && (
            <span title={row.attachmentLabels.join('\n')}>
              {row.attachmentLabels.join(', ')}
            </span>
          )}
        </div>
      )}
      <ChatUserMessage row={row} />
    </div>
  );
});

export const AssistantRowView = memo(function AssistantRowView({
  row,
  detail = 'verbose',
}: {
  row: AssistantRow;
  detail?: ProcessDetail;
}) {
  // 同上：「助手 · 时间」只在详细档；停止原因与「部分」是例外——它们说明这条
  // 回答为什么不完整，任何档位都必须说，只是换了容器（不再裹在时间戳那一行）。
  const verbose = detail === 'verbose';
  const notes = (
    <>
      {row.stopReason !== undefined && row.stopReason !== 'end_turn' && (
        <span className="row-reason">{row.stopReason}</span>
      )}
      {row.partial === true && <span className="row-reason">部分</span>}
    </>
  );
  return (
    <div className={`row row-assistant${row.streaming ? ' row-streaming' : ''}`} data-actions-reveal="hover">
      {verbose ? (
        <div className="row-meta">
          <span>助手</span>
          <span>{formatTime(row.ts)}</span>
          {notes}
        </div>
      ) : (
        (row.stopReason !== undefined && row.stopReason !== 'end_turn') || row.partial === true ? (
          <div className="row-meta row-meta-notes">{notes}</div>
        ) : null
      )}
      <ChatAssistantMessage row={row} />
      {row.streaming && <span className="caret" aria-label="正在流式输出" />}
      <MessageIconActions text={row.text} clock="end" className="row-actions-assistant" t={t} />
    </div>
  );
});

export const ApprovalRowView = memo(function ApprovalRowView({
  row,
  detail = 'verbose',
}: {
  row: ApprovalRow;
  detail?: ProcessDetail;
}) {
  const decided = row.decision !== undefined;
  return (
    <div className={`row row-approval${decided ? '' : ' row-approval-pending'}`}>
      <div className="row-meta">
        <span>审批</span>
        {/* 调用 id 是调试地址，只在详细档画；精简/标准留审批事实本身。 */}
        {detail === 'verbose' && <span className="mono">{row.callId}</span>}
        <span className={`pill ${row.decision === 'deny' ? 'pill-bad' : decided ? 'pill-good' : 'pill-muted'}`}>
          {row.decision ?? '待处理'}
        </span>
        {row.note !== undefined && <span>备注：{row.note}</span>}
      </div>
      <p>
        <span className="mono">{row.tool}</span>
        {row.reason !== undefined && <span className="muted"> — {row.reason}</span>}
      </p>
      {row.args !== undefined && <pre className="mono tool-args">{formatJson(row.args)}</pre>}
    </div>
  );
});

export const SummaryRowView = memo(function SummaryRowView({ row }: { row: SummaryRow }) {
  return (
    <div className="row row-summary">
      <div className="row-meta">
        <span>压缩摘要</span>
        {row.from !== undefined && row.to !== undefined && (
          <span className="mono">
            替换 {String(row.from)}–{String(row.to)}
          </span>
        )}
      </div>
      <Markdown text={row.text} />
    </div>
  );
});

/**
 * A `context/compressed` block. This is a note about the transcript, not a turn:
 * it names the seq range the model stopped being sent and what it reads instead.
 * The rows in that range are still on screen, marked folded, because the point of
 * the note is to make the hidden stretch visible, not to make the transcript
 * look shorter than it is.
 *
 * A payload the log could not describe completely renders here too, with the
 * `incomplete` pill and the problem spelled out: a block that hides rows must
 * never disappear quietly.
 */
export const CompressedRowView = memo(function CompressedRowView({
  row,
  detail = 'verbose',
}: {
  row: CompressedRow;
  detail?: ProcessDetail;
}) {
  const verbose = detail === 'verbose';
  const range =
    row.from !== undefined && row.to !== undefined
      ? `序号 ${String(row.from)}..${String(row.to)}`
      : row.from !== undefined
        ? `起始序号 ${String(row.from)}`
        : row.to !== undefined
          ? `结束序号 ${String(row.to)}`
          : '序号范围未知';
  // The writer's own count when it said one, otherwise the count the range
  // implies — the range is the address, the count is only a diagnostic (§4.0.3).
  const records =
    row.messages !== undefined && row.messages > 0
      ? row.messages
      : row.from !== undefined && row.to !== undefined && row.to >= row.from
        ? row.to - row.from + 1
        : undefined;
  const count = records === undefined ? '' : `（${String(records)} 条记录）`;
  // One string, not adjacent JSX expressions: JSX drops the whitespace between
  // expressions on different lines, which would glue `40` to `(29 records)`.
  // 详细档保留序号范围（调试地址）；精简/标准只说事实与条数，不画序号。
  const head = row.summary === '' ? '缺少摘要' : '摘要已替换';
  const note = verbose ? `${head} ${range}${count}` : `${head}${count}`;
  return (
    <div className={`row row-compressed${row.incomplete ? ' row-compressed-incomplete' : ''}`}>
      <div className="row-meta">
        <span>压缩</span>
        {row.incomplete && <span className="pill pill-warn">不完整</span>}
        {verbose && row.blockId !== '' && (
          <span className="mono muted" title={row.blockId}>
            {row.blockId.slice(0, 8)}
          </span>
        )}
        <span>{formatTime(row.ts)}</span>
      </div>
      <p className="mono compressed-note">{note}</p>
      {row.problem !== undefined && <p className="compressed-problem">载荷问题：{row.problem}</p>}
      {row.summary !== '' && (
        /* DSH 的压缩标记披露：标题保留 hearth 的措辞；token 计数投影里没有，恒 null。 */
        <CompactionItem
          node={{ summary: row.summary, shadowedItemCount: records ?? null, shadowedTokenCount: null }}
          title="模型实际读到的内容"
          t={t}
        />
      )}
    </div>
  );
});

export const ErrorRowView = memo(function ErrorRowView({ row }: { row: ErrorRow }) {
  return (
    <div className="row row-error">
      <div className="row-meta">
        <span>错误</span>
        {row.code !== undefined && <span className="error-code">{row.code}</span>}
        {row.retryable === true && <span className="row-reason">可重试</span>}
        <span>{formatTime(row.ts)}</span>
      </div>
      <p className="mono">{row.message}</p>
    </div>
  );
});

export const TurnRowView = memo(function TurnRowView({ row }: { row: TurnRow }) {
  return (
    <div className="row row-turn">
      <span className="turn-rule" />
      <span className="turn-label">
        turn {row.turn}
        {row.phase === 'end' ? ' 已结束' : ' 已开始'}
        {row.reason !== undefined ? `（${row.reason}）` : ''}
      </span>
      <span className="turn-rule" />
    </div>
  );
});

/**
 * The generic renderer for any event type the transcript has no view for.
 * events-v1.md §6: an old reader must survive a new log, so `future/thing`
 * renders as a titled payload dump instead of disappearing.
 */
export const EventRowView = memo(function EventRowView({ row }: { row: EventRow }) {
  const [open, setOpen] = useState(false);
  const payload = formatJson(row.payload);
  if (row.folded) {
    return (
      <div className="row row-event row-event-folded">
        <button type="button" className="link-button" onClick={() => setOpen((v) => !v)}>
          {open ? '▾' : '▸'} {row.type}
        </button>
        <span className="mono muted">序号 {String(row.seq)}</span>
        {open && payload !== '' && <pre className="mono tool-args">{payload}</pre>}
      </div>
    );
  }
  return (
    <div className="row row-event">
      <div className="row-meta">
        <span className="mono event-type">{row.type}</span>
        <span className="mono muted">序号 {String(row.seq)}</span>
        <span>{formatTime(row.ts)}</span>
      </div>
      {payload !== '' && <pre className="mono tool-args">{payload}</pre>}
    </div>
  );
});

export const ToolRowView = memo(function ToolRowView({ row }: { row: ToolRow }) {
  return (
    <div className="row row-tool">
      <ToolCard row={row} />
    </div>
  );
});

/**
 * Dispatch on `kind`; the row object identity is the memo key.
 * detail 可选，默认 verbose：rows.test.tsx 直接渲染单行不传档位，仍要看到全部
 * 调试标记；Transcript 把它当前生效的档位传进来，精简/标准据此收起标记。
 * event 行本就只在 verbose 出现（rowsForDetail 过滤），无需再门控。
 */
export const TranscriptRow = memo(function TranscriptRow({
  row,
  detail = 'verbose',
}: {
  row: Row;
  detail?: ProcessDetail;
}) {
  switch (row.kind) {
    case 'user':
      return <UserRowView row={row} detail={detail} />;
    case 'assistant':
      return <AssistantRowView row={row} detail={detail} />;
    case 'tool':
      return <ToolRowView row={row} />;
    case 'approval':
      return <ApprovalRowView row={row} detail={detail} />;
    case 'summary':
      return <SummaryRowView row={row} />;
    case 'compressed':
      return <CompressedRowView row={row} detail={detail} />;
    case 'error':
      return <ErrorRowView row={row} />;
    case 'turn':
      return <TurnRowView row={row} />;
    case 'event':
      return <EventRowView row={row} />;
  }
});