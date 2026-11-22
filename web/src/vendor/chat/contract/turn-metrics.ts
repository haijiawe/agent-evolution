// Assistant timing readings used by session statistics.

// 只读 timing/usage，参数收成结构类型（见下方 AssistantNode），故不 import 节点类型。

/** One assistant step's derivable latency facts; null marks an unrecorded part. */
export interface StepReading {
  /** step/start → first token delta, in ms. */
  ttftMs: number | null
  /** First token delta → final message, in ms. */
  decodeMs: number | null
  /** Provider-reported completion tokens. */
  outputTokens: number | null
}

interface UsageLike {
  outputTokens?: number
}

/**
 * 统计只读这几样：timing 与 usage。
 *
 * 原件把参数写成 AssistantMessageNode；我们的 legacy 切片用的是同形状的
 * LegacyAssistantNode，两者字段一致、只差外壳，所以这里收成结构类型，
 * 不改任何计算。
 */
type AssistantNode = { readonly usage?: unknown;
  readonly timing?: {
    readonly stepStartTime: number | null
    readonly firstTokenTime: number | null
    readonly completedTime: number
  }
}

function usageOutputTokens(usage: unknown): number | null {
  if (typeof usage !== 'object' || usage === null) return null
  const value = (usage as UsageLike).outputTokens
  return typeof value === 'number' && Number.isFinite(value) && value >= 0 ? value : null
}

/**
 * Read one assistant node's TTFT, decode wall time, and output tokens.
 * @param node - A settled assistant node.
 * @returns Per-part readings with `null` for unrecorded values.
 */
export function assistantStepReading(node: AssistantNode): StepReading {
  const timing = node.timing
  const ttftMs = timing !== undefined && timing.stepStartTime !== null && timing.firstTokenTime !== null
    ? Math.max(0, timing.firstTokenTime - timing.stepStartTime)
    : null
  const decodeMs = timing !== undefined && timing.firstTokenTime !== null
    ? Math.max(0, timing.completedTime - timing.firstTokenTime)
    : null
  return { ttftMs, decodeMs, outputTokens: usageOutputTokens(node.usage) }
}
