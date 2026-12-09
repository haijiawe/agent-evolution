// 替身：@deepseek-ai/dsh-token-meter/client 只被 StatsPills 当类型用。
// 字段按 StatsPills 实际读取的形状写（formatExactTokens/formatCacheHitPercent 的输入）。
export interface TokenUsageBucket {
  /** 没命中缓存的 prompt 侧计费 token。 */
  readonly uncachedInputTokens: number;
  readonly outputTokens: number;
  readonly cacheReadTokens: number;
  readonly cacheWriteTokens: number;
}

export interface TokenUsageProjection extends TokenUsageBucket {
  /** 最近一次可拆开的请求；整场均值之外用来解释冷启动。 */
  readonly latest?: TokenUsageBucket;
}
