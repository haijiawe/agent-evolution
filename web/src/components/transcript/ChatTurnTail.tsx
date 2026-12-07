// 回合尾：用 DSH 的 TurnTailNodeView 原件，而不是自己拼一行字。
//
// 原件要三样东西：一个 turn-tail 节点（带 closing 与 tokenUsage）、一份 ChatSnapshot
// （用来判断「这一轮后面还有没有内容」）、以及宿主槽。这里把它们从本树的条目投影
// 造出来——快照只是投影的另一种形状，不是第二份真相。
import { memo, useMemo } from 'react';
import type { ReactNode } from 'react';
import type { ChatEntry } from '../../state/transcript/chatEntries';
import type { ProcessDetail } from '../../state/preferences/preferences';
import type { AssistantBlock } from '../../vendor/chat/contract/conversation';
import type { ChatNode } from '../../vendor/chat/contract/chat-nodes';
import type { ChatSnapshot } from '../../vendor/chat/contract/snapshot';
import { TurnTailNodeView } from '../../vendor/chat/chat/TurnTailNodeView';
import { assistantBlocksOf } from '../../state/transcript/chatNodes';
import { t as translate } from './chatSeats';

const EMPTY_LOCATION = { get: () => undefined };

/** 造一份只覆盖这一轮的最小快照：原件问的问题只有「这一轮有哪些节点、最后一条是什么」。 */
function snapshotOf(turn: number, nodes: readonly ChatNode[]): ChatSnapshot {
  const map = new Map<string, ChatNode>();
  for (const node of nodes) map.set(node.key, node);
  const keys = nodes.map((node) => node.key);
  return {
    order: keys,
    nodes: { get: (key: string) => map.get(key) },
    locations: {
      getTurn: (index: number) => (index === turn ? keys : []),
      getStep: () => [],
    },
    navigation: { items: () => [] },
    timeline: { turnOrder: [turn], turns: new Map() },
    legacy: {},
  } as unknown as ChatSnapshot;
}

export const ChatTurnTail = memo(function ChatTurnTail({
  entry,
  entries,
  detail,
  children,
  onForkAt,
}: {
  entry: ChatEntry;
  /** 整条聊天流；原件需要的只有本轮那几条，这里自己筛。 */
  entries: readonly ChatEntry[];
  detail: ProcessDetail;
  children: ReactNode;
  /** 从本轮结束处分叉；未给时分支动作隐藏。 */
  onForkAt?: (seq: number) => void;
}) {
  const tail = entry.tail;
  const built = useMemo(() => {
    if (tail === undefined || entry.turn === null) return null;
    const turn = entry.turn;
    const rows = entries
      .filter((candidate) => candidate.turn === turn)
      .flatMap((candidate) => (candidate.kind === 'row' ? [candidate.row] : candidate.rows));
    const lastReply = [...rows].reverse().find((row) => row.kind === 'assistant' && row.text.trim() !== '');
    const nodes: ChatNode[] = [];
    let closing: { status: 'settled'; turn: number; step: number; blocks: readonly AssistantBlock[]; time: number; finalNode: { key: string; kind: 'assistant-message'; seq?: number } } | null = null;
    for (const row of rows) {
      if (row.kind !== 'assistant') continue;
      const node = {
        key: row.key,
        kind: 'assistant-step',
        target: 'chat',
        anchorSeq: row.seq,
        visibility: 'visible',
        location: { kind: 'session' },
        data: { status: 'settled', turn, step: 0, blocks: assistantBlocksOf(row), time: row.ts },
      } as unknown as ChatNode;
      nodes.push(node);
      if (row === lastReply) {
        closing = {
          status: 'settled',
          turn,
          step: 0,
          blocks: assistantBlocksOf(row),
          time: row.ts,
          finalNode: { key: row.key, kind: 'assistant-message', seq: row.seq },
        };
      }
    }
    const startedAt = rows.length > 0 ? (rows[0]?.ts ?? 0) : 0;
    const lastTs = rows.length > 0 ? (rows[rows.length - 1]?.ts ?? startedAt) : startedAt;
    const branchSeq = tail.endSeq ?? (rows.length > 0 ? rows[rows.length - 1]?.seq : undefined);
    const conversationTurn = {
      turn,
      status: 'closed' as const,
      start: rows.length > 0 ? { time: startedAt } : undefined,
      end: { time: lastTs, data: { reason: { kind: tail.reason ?? 'end_turn' } } },
      data: EMPTY_LOCATION,
    };
    const node = {
      key: `turn-tail:${String(turn)}`,
      kind: 'turn-tail',
      target: 'chat',
      anchorSeq: branchSeq,
      visibility: 'visible',
      location: { kind: 'turn', turn: conversationTurn },
      data: {
        turn,
        seq: branchSeq,
        time: lastTs,
        closing,
        branchUnavailable: onForkAt === undefined || branchSeq === undefined,
        // 只有本轮每条报了用量的消息都能拆开时才给：把「含命中的输入」当成
        // 「未命中」会同时说错两个数（缓存命中率、计费输入）。拆不开就整份不给，
        // TurnTailNodeView 会因为缺 tokenUsage 而不画用量对话框。
        ...(tail.uncachedInputTokens === undefined
          ? {}
          : {
              tokenUsage: {
                uncachedInputTokens: tail.uncachedInputTokens,
                outputTokens: tail.outputTokens ?? 0,
                ...(tail.cacheReadTokens === undefined ? {} : { cacheReadTokens: tail.cacheReadTokens }),
                ...(tail.cacheWriteTokens === undefined ? {} : { cacheWriteTokens: tail.cacheWriteTokens }),
                totalTokens:
                  tail.uncachedInputTokens +
                  (tail.cacheReadTokens ?? 0) +
                  (tail.cacheWriteTokens ?? 0) +
                  (tail.outputTokens ?? 0),
              },
            }),
      },
    } as unknown as ChatNode;
    return { node, snapshot: snapshotOf(turn, nodes) };
  }, [entries, entry.turn, tail, onForkAt]);

  if (built === null) return <>{children}</>;
  const props = {
    node: built.node,
    openFile: () => {},
    forkAt: (seq: number) => { onForkAt?.(seq); },
    renderSlot: (key: string) => (key === 'conversation.chat.turnTail' ? children : null),
    t: translate,
    useAccess: () => onForkAt !== undefined,
    useChat: (selector: (snapshot: ChatSnapshot) => unknown) => selector(built.snapshot),
    usePerformanceUsage: (selector: (mode: 'compact' | 'detailed') => unknown) =>
      selector(detail === 'verbose' ? 'detailed' : 'compact'),
    useDisclosure: () => ({ expanded: false, setExpanded: () => {}, toggle: () => {} }),
  };
  return <TurnTailNodeView {...(props as unknown as Parameters<typeof TurnTailNodeView>[0])} />;
});
