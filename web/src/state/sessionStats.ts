// 会话统计条要的那几个事实，从行投影里如实折出来。
//
// 统计条的算法在 vendor/chat/chat/StatsPills.tsx 的 deriveStats 里（逐字搬来的
// 原件），它只认两种节点：已落定的助手消息与已结束的工具调用。这里负责把我们
// 的行翻译成那两种节点，并且**只翻译日志真记下来的东西**：
//
// - 回合号来自 turn/start 与 turn/end 行（行投影保留它们，哪怕显示时被折起）。
// - 一步的耗时来自 assistant/message 的 durationMs（契约 §4.0 里写明）。
// - 一次工具调用的耗时来自 tool/result 的 meta.durationMs；那个字段是可选的，
//   没记就整条不算，绝不用「结果到达时刻减现在」之类的猜测补上。
// - 首 token 时刻本树没有记（SSE 只在结束时落一条 assistant/message），所以
//   firstTokenTime 一律 null；原件对 null 的处理是「TTFT 与解码速度留空」，
//   那正是我们该显示的东西。
//
// 已知边界：工具行的 ts 是**调用**那一刻（合并结果行时保留调用行的时间戳），
// 所以结束时刻按 ts + meta.durationMs 算。若某个窗口是从半途开始的、只有结果行，
// 该工具会多算一个自己的时长——它仍然是日志里的事实，只是起点选了保守的一侧。
import type { Row, ToolRow } from './rows';
import type { LegacyConversationNode } from '../vendor/chat/contract/snapshot';
import type { TokenUsageProjection } from '../vendor/chat/contract/token-meter';

/** meta.durationMs，只认有限非负数；别的形状当作没记。 */
function metaDuration(meta: unknown): number | undefined {
  if (typeof meta !== 'object' || meta === null) return undefined;
  const value = (meta as { durationMs?: unknown }).durationMs;
  return typeof value === 'number' && Number.isFinite(value) && value >= 0 ? value : undefined;
}

/**
 * 把行投影折成统计条认的节点序列。
 * @param rows 行投影（顺序即事件顺序）。
 * @returns 助手消息与已结束的工具调用，别的行不产生节点。
 */
export function statsNodesOf(rows: readonly Row[]): LegacyConversationNode[] {
  const nodes: LegacyConversationNode[] = [];
  let turn = 0;
  for (const row of rows) {
    if (row.kind === 'turn') {
      turn = row.turn;
      continue;
    }
    if (row.kind === 'assistant') {
      // 流式中的行还没有最终文本，算进计时会把一段进行中的时间当成已完成。
      if (row.streaming) continue;
      const timing = row.durationMs === undefined
        ? undefined
        : {
            // 结束时刻减去作者记下的时长，就是这一步开始等模型的那一刻。
            stepStartTime: Math.max(0, row.ts - row.durationMs),
            firstTokenTime: null,
            completedTime: row.ts,
          };
      nodes.push({
        kind: 'assistant',
        turn,
        time: row.ts,
        ...(timing === undefined ? {} : { timing }),
        ...(row.usage === undefined ? {} : { usage: row.usage }),
      });
      continue;
    }
    if (row.kind !== 'tool') continue;
    const tool = row as ToolRow;
    const duration = metaDuration(tool.meta);
    // 没结束、或结果里没记时长：这条不参与统计，而不是按 0 计。
    if (!tool.done || duration === undefined) continue;
    nodes.push({ kind: 'tool-result', time: tool.ts + duration, callTime: tool.ts });
  }
  return nodes;
}

/**
 * 整份日志的 token 用量，折成 StatsPills 的 UsagePill 认的三个互斥桶。
 *
 * 三个桶必须相加等于「计费输入」：未命中 + 命中读取 + 缓存写入。所以这里只
 * 统计**能拆开**的行：
 *
 * - 行里有 `uncachedInputTokens` → 直接用（本版起每条 assistant/message 都有）。
 * - 行里只有 `inputTokens`、且没有任何缓存桶 → 整个输入就是未命中，直接用
 *   （没有缓存可命中的时候，两种方言说的是同一件事）。
 * - 行里只有 `inputTokens`、却带着缓存桶 → 拆不开。有的方言的 inputTokens
 *   含命中（OpenAI 的 prompt_tokens），有的不含（Messages 的 input_tokens）；
 *   同一棵树里两种日志都存在。此时**不猜**：整份会话退回 undefined，用量条不画。
 *   少一个数字，胜过一个看起来精确的错数字。
 *
 * @param rows 行投影（顺序即事件顺序）。
 * @returns 三个桶与输出；拆不开或全无记载时 undefined。
 */
export function tokenUsageOf(rows: readonly Row[]): TokenUsageProjection | undefined {
  let uncached = 0;
  let cacheRead = 0;
  let cacheWrite = 0;
  let output = 0;
  let sawAny = false;
  for (const row of rows) {
    if (row.kind !== 'assistant' || row.usage === undefined) continue;
    const usage = row.usage;
    sawAny = true;
    const read = usage.cacheReadTokens ?? 0;
    const write = usage.cacheWriteTokens ?? 0;
    if (usage.uncachedInputTokens !== undefined) {
      uncached += usage.uncachedInputTokens;
    } else if (usage.inputTokens !== undefined) {
      if (read + write > 0) return undefined;
      uncached += usage.inputTokens;
    }
    cacheRead += read;
    cacheWrite += write;
    output += usage.outputTokens ?? 0;
  }
  if (!sawAny) return undefined;
  return {
    uncachedInputTokens: uncached,
    outputTokens: output,
    cacheReadTokens: cacheRead,
    cacheWriteTokens: cacheWrite,
  };
}
