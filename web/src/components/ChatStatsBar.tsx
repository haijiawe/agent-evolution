// 会话统计条：composer 上方那一条「N 轮 · M 步 / 模型用时 / 工具用时」。
//
// 画它的是逐字搬来的 StatsPills（vendor/chat/chat/StatsPills.tsx），这里只提供它
// 要的三个座位：会话快照、服务端投影（本树没有，如实返回 undefined，让它走原件
// 自带的窗口折叠）、呈现策略。数字全部来自 state/sessionStats.ts 折出来的真实
// 时间戳；探不出来的（首 token 时刻）留空，绝不补零。
import { useMemo } from 'react';
import { ActivityPill, UsagePill } from '../vendor/chat/chat/StatsPills';
import { EMPTY_CHAT_SNAPSHOT } from '../vendor/chat/contract/snapshot';
import type { ChatSnapshot } from '../vendor/chat/contract/snapshot';
import type { PerformanceUsageMode } from '../vendor/chat/contract/slots';
import type { UseProjection } from '../vendor/chat/shims/session-controller';
import { statsNodesOf, tokenUsageOf } from '../state/sessionStats';
import type { Row } from '../state/rows';
import { statsCountText } from '../i18n';
import { t } from './chatSeats';

export interface ChatStatsBarProps {
  rows: readonly Row[];
  /**
   * 行的新鲜度信号：`rows` 是累加器内部那个数组，push 进去时身份不变，
   * 只依赖它会让统计停在第一次算出来的结果上（Transcript 踩过同一个坑）。
   */
  rowKeys: readonly string[];
}

/**
 * 本树没有服务端投影；返回 undefined 让原件退到自己的窗口折叠。
 * `tokenUsage` 是例外：它由本文件从行投影折出来（见 state/sessionStats.ts），
 * 因为「计费输入的三个桶」不是一个窗口折叠，而是整份日志的账。
 */
const NO_PROJECTION: UseProjection = () => undefined;

/** 详细档：显示轮/步与耗时；紧凑档在本树没有解码速度可报，会什么都不画。 */
const USE_PERFORMANCE_USAGE = <T,>(selector: (value: PerformanceUsageMode) => T): T => selector('detailed');

export function ChatStatsBar({ rows, rowKeys }: ChatStatsBarProps) {
  const nodes = useMemo(() => statsNodesOf(rows), [rows, rowKeys]);
  // 拆不开用量时是 undefined：用量条自己会隐藏，不画一个猜出来的拆分。
  const tokenUsage = useMemo(() => tokenUsageOf(rows), [rows, rowKeys]);
  const useProjection: UseProjection = <K extends keyof import('../vendor/chat/shims/session-controller').ProjectionMap>(
    key: K,
  ) => (key === 'tokenUsage' ? (tokenUsage as never) : undefined);
  const snapshot = useMemo<ChatSnapshot>(() => ({
    ...EMPTY_CHAT_SNAPSHOT,
    legacy: { ...EMPTY_CHAT_SNAPSHOT.legacy, nodes },
  }), [nodes]);
  // 原件的座位签名是选择器钩子；这里它就是「对这份快照取值」，不需要订阅。
  const useChat = <U,>(selector: (value: ChatSnapshot) => U): U => selector(snapshot);
  if (nodes.length === 0) return null;
  // The vendored pill asks for one template with two counts. Give it units that
  // already agree with their count, so English does not say "1 turns · 1 steps".
  const statsT: typeof t = (key, params) => {
    if (key === 'stats.counts') {
      return statsCountText(Number(params?.['turns'] ?? 0), Number(params?.['steps'] ?? 0));
    }
    return t(key, params);
  };
  return (
    <div className="chat-stats" data-chat-stats>
      <ActivityPill useChat={useChat} useProjection={NO_PROJECTION} usePerformanceUsage={USE_PERFORMANCE_USAGE} t={statsT} />
      <UsagePill useChat={useChat} useProjection={useProjection} usePerformanceUsage={USE_PERFORMANCE_USAGE} t={t} />
    </div>
  );
}
