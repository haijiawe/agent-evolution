// 聊天流：按条目渲染，而不是按行。
//
// 一轮（turn）里 Reader 想看到的是「过程 → 回答」，不是「llm/call、tool/call、
// step/end 三行」。DSH 的 ChatGroupSeat 正是这个形状：一条可折叠的头（「读取
// 文件、编辑文件」），展开后逐行看细节。折叠与展开由那个原件自己管。
// 这里只做两件事：分组结论来自 state/transcript/chatEntries.ts，详细档不折（DSH 的 flat）。
import { memo, useMemo } from 'react';
import type { ReactNode } from 'react';
import type { ChatEntry, TurnTail } from '../../state/transcript/chatEntries';
import type { TurnChangeTurn } from '../../state/transcript/turnChanges';
import type { ProcessDetail } from '../../state/preferences/preferences';
import { TranscriptRow } from './TranscriptRow';
import { ChatProcessGroup } from './ChatProcessGroup';
import { ChatTurnTail } from './ChatTurnTail';
import { ChatTurnChange } from './ChatTurnChange';
import { replyText, t as tx } from '../../i18n';


export function formatDuration(ms: number): string {
  if (!Number.isFinite(ms) || ms < 0) return '';
  if (ms < 1000) return tx("dyn.d08767061a", { v1: String(Math.round(ms)) });
  if (ms < 60_000) return tx("dyn.124723f0e0", { v1: (ms / 1000).toFixed(1) });
  const minutes = Math.floor(ms / 60_000);
  const seconds = Math.round((ms % 60_000) / 1000);
  return seconds === 0 ? tx("dyn.1eff700939", { v1: String(minutes) }) : tx("dyn.090a37fc22", { v1: String(minutes), v2: String(seconds) });
}

export function formatTokens(count: number): string {
  if (count < 1000) return String(count);
  if (count < 1_000_000) return `${(count / 1000).toFixed(1)}k`;
  return `${(count / 1_000_000).toFixed(1)}M`;
}

/**
 * 回合尾：这一轮用了几条回复、多少次工具、多久、多少 token。
 *
 * 用法只报**看得见**的那部分：提示词档位把工具卡收起时 toolCalls 是 0，这里就
 * 不写「0 次工具调用」——那会变成一句关于日志的谎。完全凑不出内容时返回空串，
 * 调用方据此不画这一行。
 */
export function turnTailText(tail: TurnTail): string {
  const parts: string[] = [];
  if (tail.replies > 0) parts.push(replyText(tail.replies));
  if (tail.toolCalls > 0) parts.push(tx("dyn.9a45881ea4", { v1: String(tail.toolCalls) }));
  if (tail.durationMs !== undefined) {
    const duration = formatDuration(tail.durationMs);
    if (duration !== '') parts.push(duration);
  }
  // 拆分过就用拆分值相加：含命中的 inputTokens 加上命中桶会把同一批 token 数两遍。
  const tokens = tail.uncachedInputTokens === undefined
    ? (tail.inputTokens ?? 0) + (tail.outputTokens ?? 0)
    : tail.uncachedInputTokens + (tail.cacheReadTokens ?? 0) + (tail.cacheWriteTokens ?? 0) + (tail.outputTokens ?? 0);
  if (tail.inputTokens !== undefined || tail.outputTokens !== undefined) {
    if (tokens > 0) parts.push(`${formatTokens(tokens)} tokens`);
  }
  return parts.join(' · ');
}

/** 回合尾只在这一轮真的结束了、且有内容可写时画。 */
function tailOf(entry: ChatEntry, detail: ProcessDetail): string {
  if (!entry.last || entry.tail === undefined) return '';
  if (detail === 'brief') return '';
  return turnTailText(entry.tail);
}

export const ChatFlowEntry = memo(function ChatFlowEntry({
  entry,
  detail,
  entries,
  change,
  onOpenChanges,
  onForkAt,
}: {
  entry: ChatEntry;
  detail: ProcessDetail;
  /** 整条聊天流：回合尾的原件要据此判断「这一轮后面还有没有内容」。 */
  entries: readonly ChatEntry[];
  /** 这一轮实际写过的文件与行数；没有就是 null。 */
  change?: TurnChangeTurn | null;
  /** 打开右栏的逐文件改动；没给就只读不点。 */
  onOpenChanges?: (turn: number) => void;
  /** 从本轮结束处分叉；未给时分支动作隐藏。 */
  onForkAt?: (seq: number) => void;
}) {
  const tail = tailOf(entry, detail);
  const branchSeq =
    entry.kind === 'row'
    && entry.row.kind === 'assistant'
    && !entry.row.streaming
    && entry.turn !== null
      ? entries.find((candidate) => candidate.turn === entry.turn && candidate.tail?.endSeq !== undefined)?.tail?.endSeq
      : undefined;
  const changeRow = change !== undefined && change !== null && onOpenChanges !== undefined
    ? <ChatTurnChange turn={change} onOpen={onOpenChanges} />
    : null;
  let body: ReactNode;
  if (entry.kind === 'row') {
    body = (
      <TranscriptRow
        row={entry.row}
        detail={detail}
        {...(branchSeq === undefined ? {} : { branchSeq })}
        {...(onForkAt === undefined ? {} : { onForkAt })}
      />
    );
  } else if (detail !== 'verbose' && entry.rows.some((row) => row.kind === 'tool')) {
    // 过程组用 DSH 的 ChatGroupSeat 原件（头、图标、展开体都是它的），
    // 折叠状态也归它；这里的 CSS 只补一条它缺的 motion 替身。
    body = <ChatProcessGroup entry={entry} detail={detail} />;
  } else {
    // 详细档平铺：这是 DSH 的 stepGrouping 'flat' 形态——读者要的是每一条原始的
    // 工具与步骤，再折一层就与档位的承诺相反。只有事件行的「过程」也走这里：
    // 给「1 条过程记录」配个折叠头既没说做了什么，又要点一下才看见一行。
    body = entry.rows.map((row) => <TranscriptRow key={row.key} row={row} detail={detail} />);
  }
  return (
    <>
      {body}
      {tail !== '' && (
        <ChatTurnTail entry={entry} entries={entries} detail={detail} {...(onForkAt === undefined ? {} : { onForkAt })}>
          <div className="chat-turn-foot">
            <div className="chat-turn-tail">{tail}</div>
            {changeRow}
          </div>
        </ChatTurnTail>
      )}
    </>
  );
});

/** 渲染整条聊天流。给测试与将来的只读回放用；Transcript 自己按虚拟化窗口切片。 */
export function ChatFlow({
  entries,
  detail,
  turnChanges,
  onOpenChanges,
}: {
  entries: readonly ChatEntry[];
  detail: ProcessDetail;
  /** 每轮写过的文件；按轮号取用，空轮不画改动行。 */
  turnChanges?: readonly TurnChangeTurn[];
  onOpenChanges?: (turn: number) => void;
}) {
  const changes = useMemo(
    () => new Map((turnChanges ?? []).map((turn) => [turn.turn, turn] as const)),
    [turnChanges],
  );
  const rendered = useMemo(
    () => entries.map((entry) => (
      <ChatFlowEntry
        key={entry.key}
        entry={entry}
        detail={detail}
        entries={entries}
        change={entry.turn === null ? null : (changes.get(entry.turn) ?? null)}
        onOpenChanges={onOpenChanges}
      />
    )),
    [entries, detail, changes, onOpenChanges],
  );
  return <>{rendered}</>;
}
