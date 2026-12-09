// Projection: rows → DSH 形状的聊天流条目。
//
// DSH 的中列不是「一行一条日志」：一轮（turn）里的工具调用与步进事件被折成一条
// 可展开的「过程」，读者看到的是「过程 → 回答」。这个文件只做分组与档位过滤，
// 不解释行里的内容——那仍然是 rows.ts 的事。
//
// 为什么分组要有 turn/start、turn/end 参与，即使它们不画：档位会把这些结构行
// 过滤掉，而「哪一条是本轮最后一条」是回合尾（耗时、用量）唯一的落点。先按
// 结构分组、再按档位决定画不画，两件事才互不牵连。

import type { Row } from './rows';
import { rowVisibleAtDetail } from './rows';
import type { ProcessDetail } from '../preferences/preferences';

/** 一轮的汇总，给回合尾画：几条回复、多少 token、跑了多久。 */
export interface TurnTail {
  /** assistant/message 的条数。 */
  readonly replies: number;
  /** 工具调用次数。档位把它们收起来时这里也是 0——只报看得见的。 */
  readonly toolCalls: number;
  /** 提示侧输入，按作者写下的原值（可能含缓存命中，见 uncachedInputTokens）。 */
  readonly inputTokens?: number;
  readonly outputTokens?: number;
  /**
   * 提示侧输入里没命中缓存的那一半（契约 §4.0.15）。只有本轮每条报了用量的
   * 助手消息都能拆开时才给；拆不开就不出现——见 usageNumbers 的注释。
   */
  readonly uncachedInputTokens?: number;
  /** 命中读取的缓存 token；同样是「每条都报」才给。 */
  readonly cacheReadTokens?: number;
  /** 写入缓存的 token；同样是「每条都报」才给。 */
  readonly cacheWriteTokens?: number;
  /** 本轮首尾事件的时间差。只在这一轮已经结束、且时间可信时给。 */
  readonly durationMs?: number;
  /** turn/end 的 reason。 */
  readonly reason?: string;
  /** turn/end 的 seq；分叉必须切在完整回合之后。 */
  readonly endSeq?: number;
}

/** 一条可展开的过程：本轮的工具卡与步进事件。 */
export interface ProcessEntry {
  readonly kind: 'process';
  readonly key: string;
  readonly rows: readonly Row[];
  readonly turn: number | null;
  /** 本轮还在跑（有 turn/start 没等到 turn/end）。 */
  readonly running: boolean;
  readonly startedAt: number;
  readonly endedAt: number;
  /** 本轮最后一条：回合尾挂在它后面。 */
  readonly last: boolean;
  readonly tail?: TurnTail;
}

/** 一条直接画的行：用户消息、助手回答、审批、错误、压缩提示。 */
export interface RowEntry {
  readonly kind: 'row';
  readonly key: string;
  readonly row: Row;
  readonly turn: number | null;
  readonly last: boolean;
  readonly tail?: TurnTail;
}

export type ChatEntry = ProcessEntry | RowEntry;

export interface ChatFlowResult {
  readonly entries: ChatEntry[];
  /** 这个档位没有画出来的行数，给「已收起 N 行」用。 */
  readonly hidden: number;
}

interface TurnStats {
  replies: number;
  toolCalls: number;
  inputTokens: number;
  outputTokens: number;
  uncachedInputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
  sawInput: boolean;
  sawOutput: boolean;
  sawUncached: boolean;
  sawCacheRead: boolean;
  sawCacheWrite: boolean;
  /** 有一条消息报了带缓存的 inputTokens 却没有未命中桶：本轮账拆不开。 */
  splitUnknown: boolean;
  firstTs: number;
  lastTs: number;
  reason?: string;
  endSeq?: number;
  ended: boolean;
}

interface RawRow {
  readonly kind: 'row';
  readonly row: Row;
  readonly turn: number | null;
}

interface RawProcess {
  readonly kind: 'process';
  readonly rows: Row[];
  readonly turn: number | null;
}

type RawBlock = RawRow | RawProcess;

function statsOf(map: Map<number, TurnStats>, turn: number, ts: number): TurnStats {
  let stats = map.get(turn);
  if (stats === undefined) {
    stats = {
      replies: 0, toolCalls: 0, inputTokens: 0, outputTokens: 0,
      uncachedInputTokens: 0, cacheReadTokens: 0, cacheWriteTokens: 0,
      sawInput: false, sawOutput: false, sawUncached: false, sawCacheRead: false, sawCacheWrite: false,
      splitUnknown: false, firstTs: ts || 0, lastTs: ts || 0, ended: false,
    };
    map.set(turn, stats);
  }
  if (ts > 0) {
    if (stats.firstTs === 0) stats.firstTs = ts;
    stats.lastTs = ts;
  }
  return stats;
}

function tailOf(stats: TurnStats | undefined): TurnTail | undefined {
  if (stats === undefined) return undefined;
  const durationMs = stats.ended && stats.firstTs > 0 && stats.lastTs > stats.firstTs
    ? stats.lastTs - stats.firstTs
    : undefined;
  return {
    replies: stats.replies,
    toolCalls: stats.toolCalls,
    ...(stats.sawInput ? { inputTokens: stats.inputTokens } : {}),
    ...(stats.sawOutput ? { outputTokens: stats.outputTokens } : {}),
    // 拆不开的账一个桶都不给：给了会让「输入（未命中缓存）」这个标签说假话。
    ...(!stats.splitUnknown && stats.sawUncached ? { uncachedInputTokens: stats.uncachedInputTokens } : {}),
    ...(!stats.splitUnknown && stats.sawCacheRead ? { cacheReadTokens: stats.cacheReadTokens } : {}),
    ...(!stats.splitUnknown && stats.sawCacheWrite ? { cacheWriteTokens: stats.cacheWriteTokens } : {}),
    ...(durationMs === undefined ? {} : { durationMs }),
    ...(stats.reason === undefined ? {} : { reason: stats.reason }),
    ...(stats.endSeq === undefined ? {} : { endSeq: stats.endSeq }),
  };
}

/**
 * 一条消息的用量，拆成「总量 + 三个桶」。
 *
 * `uncached` 的推导只有一种情况是事实而不是猜测：没报未命中桶、也没有任何
 * 缓存桶——此时整份输入就是没命中，两种方言说的是同一件事。报了缓存桶却缺
 * 未命中桶，说明这条日志写在 §4.0.15 之前，拆不开；调用方据此把本轮标记为
 * `splitUnknown`，回合尾宁可不画用量对话框，也不摆一个看起来精确的错拆分。
 */
function usageNumbers(usage: unknown): {
  input?: number;
  output?: number;
  uncached?: number;
  cacheRead?: number;
  cacheWrite?: number;
} {
  if (typeof usage !== 'object' || usage === null) return {};
  const record = usage as Record<string, unknown>;
  const pick = (key: string): number | undefined => {
    const value = record[key];
    return typeof value === 'number' && Number.isFinite(value) && value >= 0 ? value : undefined;
  };
  const cacheRead = pick('cacheReadTokens');
  const cacheWrite = pick('cacheWriteTokens');
  const input = pick('inputTokens');
  const explicit = pick('uncachedInputTokens');
  const uncached = explicit ?? (input !== undefined && (cacheRead ?? 0) === 0 && (cacheWrite ?? 0) === 0 ? input : undefined);
  return {
    ...(input === undefined ? {} : { input }),
    ...(pick('outputTokens') === undefined ? {} : { output: pick('outputTokens') }),
    ...(uncached === undefined ? {} : { uncached }),
    ...(cacheRead === undefined ? {} : { cacheRead }),
    ...(cacheWrite === undefined ? {} : { cacheWrite }),
  };
}

/**
 * Project rows into chat entries. `detail` decides which rows are drawn, and
 * turn/start & turn/end stay structural unless the reader asked for everything.
 */
export function chatFlow(rows: readonly Row[], detail: ProcessDetail): ChatFlowResult {
  const blocks: RawBlock[] = [];
  const stats = new Map<number, TurnStats>();
  const openTurns = new Set<number>();
  let hidden = 0;
  let turn: number | null = null;
  let buffer: Row[] | null = null;

  const flush = (): void => {
    if (buffer !== null && buffer.length > 0) {
      blocks.push({ kind: 'process', rows: buffer, turn });
    }
    buffer = null;
  };

  for (const row of rows) {
    if (row.kind === 'turn') {
      flush();
      if (row.phase === 'start') {
        turn = row.turn;
        openTurns.add(row.turn);
        statsOf(stats, row.turn, row.ts);
      } else {
        openTurns.delete(row.turn);
        const current = statsOf(stats, row.turn, row.ts);
        current.ended = true;
        current.endSeq = row.seq;
        if (row.reason !== undefined) current.reason = row.reason;
      }
      if (detail === 'verbose') {
        blocks.push({ kind: 'row', row, turn });
      } else {
        hidden += 1;
      }
      continue;
    }
    // 模型「我要调用工具」的那一步：assistant/message 的正文是空的，
    // stopReason 是 tool_use。它读不出任何内容，而同一件事工具卡已经说清楚了
    // （DSH 也不把它画成一条消息）。留着它会在正文里多一个空气泡，还会被算进
    // 「N 条回复」——真机上是「2 条回复」配一句回答。
    //
    // 流式思考是唯一的例外：思考 delta 先于正文到达，正文还是空的时候它必须
    // 能画出来，否则用户又只剩「正在思考」。最终事件落定后若仍没有正文，
    // 这条行照旧不画，避免把「只调用工具」的步骤变成一条空气泡。
    const streamingThought = row.kind === 'assistant'
      && row.streaming
      && row.reasoning !== undefined
      && row.reasoning.trim() !== '';
    if (row.kind === 'assistant' && row.text.trim() === '' && !streamingThought) {
      continue;
    }
    if (!rowVisibleAtDetail(row, detail)) {
      // 这一行在这个档位看不见，但它不该把过程切碎：标准档把 step/start、
      // step/end、llm/call 都收起来了，如果它们也 flush，一轮里每一步的工具卡
      // 都会变成一个独立的过程组——真机上读到的是一串「运行命令」「运行命令」
      // 「运行命令」，八组，每组一次调用。读者要的是「这一轮干了什么」，所以
      // 不可见的行只记数，不打断正在攒的过程。
      hidden += 1;
      continue;
    }
    if (turn !== null) {
      const current = statsOf(stats, turn, row.ts);
      if (row.kind === 'assistant') {
        current.replies += 1;
        const numbers = usageNumbers(row.usage);
        if (numbers.input !== undefined) {
          current.inputTokens += numbers.input;
          current.sawInput = true;
        }
        if (numbers.output !== undefined) {
          current.outputTokens += numbers.output;
          current.sawOutput = true;
        }
        if (numbers.uncached !== undefined) {
          current.uncachedInputTokens += numbers.uncached;
          current.sawUncached = true;
        } else if (numbers.input !== undefined) {
          // 报了输入、却既没有未命中桶也没有别的可推断依据：这轮的账拆不开。
          current.splitUnknown = true;
        }
        if (numbers.cacheRead !== undefined) {
          current.cacheReadTokens += numbers.cacheRead;
          current.sawCacheRead = true;
        }
        if (numbers.cacheWrite !== undefined) {
          current.cacheWriteTokens += numbers.cacheWrite;
          current.sawCacheWrite = true;
        }
      }
      if (row.kind === 'tool') current.toolCalls += 1;
    }
    if (row.kind === 'tool' || row.kind === 'event') {
      if (buffer === null) buffer = [];
      buffer.push(row);
      continue;
    }
    flush();
    blocks.push({ kind: 'row', row, turn });
  }
  flush();

  const entries: ChatEntry[] = [];
  for (let index = 0; index < blocks.length; index += 1) {
    const block = blocks[index];
    if (block === undefined) continue;
    const next = blocks[index + 1];
    const last = next === undefined || next.turn !== block.turn;
    const tail = last && block.turn !== null ? tailOf(stats.get(block.turn)) : undefined;
    if (block.kind === 'row') {
      entries.push({
        kind: 'row', key: block.row.key, row: block.row, turn: block.turn, last,
        ...(tail === undefined ? {} : { tail }),
      });
      continue;
    }
    const first = block.rows[0];
    const lastRow = block.rows[block.rows.length - 1];
    if (first === undefined || lastRow === undefined) continue;
    entries.push({
      kind: 'process',
      key: `proc:${String(block.turn ?? 0)}:${first.key}`,
      rows: block.rows,
      turn: block.turn,
      running: block.turn !== null && openTurns.has(block.turn),
      startedAt: first.ts,
      endedAt: lastRow.ts,
      last,
      ...(tail === undefined ? {} : { tail }),
    });
  }
  return { entries, hidden };
}

/** 条目里第一条行，用来算行距（与 flowGapBefore 的输入对齐）。 */
export function entryFirstRow(entry: ChatEntry): Row {
  return entry.kind === 'row' ? entry.row : entry.rows[0] as Row;
}

/** 条目里最后一条行。 */
export function entryLastRow(entry: ChatEntry): Row {
  if (entry.kind === 'row') return entry.row;
  return entry.rows[entry.rows.length - 1] as Row;
}

/**
 * 找一条日志序列号落在这个条目集的哪一条上。
 *
 * 执行图的一个节点可能指向标准档没有单独画出来的行（`step/start`、
 * `llm/call`），所以先找包含该 seq 的条目；找不到再退回同一回合的过程条目，
 * 最后退回该回合第一条可见条目。退回的是「这一轮」而不是「这一行」，
 * 调用方必须知道这一点；返回 `undefined` 表示这条日志在当前档位没有落点。
 */
export function entryForSeq(
  entries: readonly ChatEntry[],
  seq: number,
  turn?: number,
): ChatEntry | undefined {
  for (const entry of entries) {
    if (entry.kind === 'row') {
      if (entry.row.seq === seq) return entry;
      continue;
    }
    if (entry.rows.some((row) => row.seq === seq)) return entry;
  }
  if (turn === undefined) return undefined;
  let fallback: ChatEntry | undefined;
  for (const entry of entries) {
    if (entry.turn !== turn) continue;
    if (entry.kind === 'process') return entry;
    fallback ??= entry;
  }
  return fallback;
}

/** 右侧回合轨的一条：一轮一个刻度。 */
export interface RailTurn {
  readonly turn: number;
  /** 空格压平、按字符截断的提问预览。 */
  readonly prompt: string;
  /** 同法处理后的最后一条回答预览；这一轮没有回答就是空串。 */
  readonly response: string;
  /** 这一轮第一个条目在本条目集里的 key，点刻度时用它找回滚动位置。 */
  readonly key: string;
}

/** 预览文本的上限：轨道提示框里两行字，再多也读不完。 */
const PREVIEW_LIMIT = 160;

/** 压平换行与连续空格，按字符（不是字节）截断。 */
function previewOf(text: string): string {
  const flat = text.replace(/\s+/g, ' ').trim();
  return flat.length <= PREVIEW_LIMIT ? flat : flat.slice(0, PREVIEW_LIMIT) + '…';
}

/**
 * 条目集 → 回合轨的数据。只报**这个档位画得出来**的轮：档位把某轮全收起来时，
 * 轨道上留一个点不动的刻度没有意义（点了也只能回到一个空位置）。
 * 轮号来自条目本身，所以 verbose 档（每轮都有 turn/start 结构行）与标准档
 * （结构行收起）得到同一条轨道。
 */
export function railItemsOf(entries: readonly ChatEntry[]): RailTurn[] {
  const byTurn = new Map<number, { key: string; prompt: string; response: string }>();
  for (const entry of entries) {
    if (entry.turn === null) continue;
    const rows = entry.kind === 'row' ? [entry.row] : entry.rows;
    let slot = byTurn.get(entry.turn);
    if (slot === undefined) {
      slot = { key: entry.key, prompt: '', response: '' };
      byTurn.set(entry.turn, slot);
    }
    for (const row of rows) {
      if (row.kind === 'user' && slot.prompt === '') slot.prompt = previewOf(row.text);
      else if (row.kind === 'assistant' && row.text.trim() !== '') slot.response = previewOf(row.text);
    }
  }
  return [...byTurn.entries()]
    .sort(([left], [right]) => left - right)
    .map(([turn, slot]) => ({ turn, prompt: slot.prompt, response: slot.response, key: slot.key }));
}

