// 统计条真的画出数字，且没数字时不占位。
import { describe, expect, it } from 'vitest';
import { mount } from '../../test/render';
import { ChatStatsBar } from './ChatStatsBar';
import type { Row } from '../../state/transcript/rows';

function turn(turnNumber: number, phase: 'start' | 'end', ts: number): Row {
  return { kind: 'turn', key: `turn:${String(turnNumber)}:${phase}`, seq: ts, ts, turn: turnNumber, phase };
}

function assistant(seq: number, ts: number, durationMs: number, usage?: Row extends { usage?: infer U } ? U : never, firstTokenMs?: number): Row {
  return {
    kind: 'assistant', key: `assistant:${String(seq)}`, seq, ts, text: 'ok', streaming: false, durationMs,
    ...(usage === undefined ? {} : { usage }),
    ...(firstTokenMs === undefined ? {} : { firstTokenMs }),
  } as Row;
}

function context(seq: number, extra: Record<string, unknown> = {}): Row {
  return { kind: 'context', key: `context:${String(seq)}`, seq, ts: seq, ...extra } as Row;
}

describe('ChatStatsBar', () => {
  it('画出轮数与步数，并按时长给出可打开的明细', () => {
    const rows: Row[] = [
      turn(1, 'start', 0), assistant(2, 1_000, 400),
      turn(1, 'end', 1_100), turn(2, 'start', 1_200), assistant(4, 2_000, 600),
    ];
    const view = mount(<ChatStatsBar rows={rows} rowKeys={rows.map((row) => row.key)} />);
    const text = view.container.textContent ?? '';
    expect(view.container.querySelector('[data-chat-stats]')).not.toBeNull();
    expect(text).toContain('2 轮');
    expect(text).toContain('2 步');
    view.unmount();
  });

  it('有首 token 时刻时把剩余时长画成解码速度', () => {
    const rows: Row[] = [
      turn(1, 'start', 0),
      // 2000 结束，整次 1000ms；首 token 在第 400ms，所以解码窗口是 600ms。
      // 300 个输出 token / 0.6s = 500 tokens/s。
      assistant(2, 2_000, 1_000, { uncachedInputTokens: 100, outputTokens: 300 } as never, 400),
    ];
    const view = mount(<ChatStatsBar rows={rows} rowKeys={rows.map((row) => row.key)} />);
    const text = view.container.textContent ?? '';
    expect(text).toContain('500 tokens/秒');
    view.unmount();
  });

  it('没有首 token 时刻时不画速度：不拿整次调用冒充解码窗口', () => {
    const rows: Row[] = [
      turn(1, 'start', 0),
      assistant(2, 2_000, 1_000, { uncachedInputTokens: 100, outputTokens: 300 } as never),
    ];
    const view = mount(<ChatStatsBar rows={rows} rowKeys={rows.map((row) => row.key)} />);
    expect(view.container.textContent).not.toContain('tokens/秒');
    view.unmount();
  });

  it('一行可算的东西都没有（只有事件行）时不渲染', () => {
    const rows: Row[] = [
      { kind: 'event', key: 'evt:1', seq: 1, ts: 0, type: 'session/start', payload: {}, folded: true },
    ];
    const view = mount(<ChatStatsBar rows={rows} rowKeys={['evt:1']} />);
    expect(view.container.querySelector('[data-chat-stats]')).toBeNull();
    view.unmount();
  });

  it('把拆开的用量画成整场总量与缓存命中', () => {
    const rows: Row[] = [
      turn(1, 'start', 0),
      assistant(2, 1_000, 100, { uncachedInputTokens: 100, cacheReadTokens: 50, outputTokens: 20 } as never),
    ];
    const view = mount(<ChatStatsBar rows={rows} rowKeys={rows.map((row) => row.key)} />);
    const usage = view.container.querySelector('[data-composer-stat="usage"]');
    expect(usage).not.toBeNull();
    // 计费输入 100+50，加输出 20 = 170；命中率 50/150 取整 33%。
    expect(usage?.textContent).toContain('170 tokens');
    expect(usage?.textContent).toContain('33%');
    view.unmount();
  });

  it('把整场命中与最近一次分开画，避免冷启动把整场均值读成当前值', () => {
    const rows: Row[] = [
      turn(1, 'start', 0),
      assistant(2, 1_000, 100, { uncachedInputTokens: 900, outputTokens: 10 } as never),
      assistant(3, 2_000, 100, { uncachedInputTokens: 10, cacheReadTokens: 90, outputTokens: 10 } as never),
    ];
    const view = mount(<ChatStatsBar rows={rows} rowKeys={rows.map((row) => row.key)} />);
    const usage = view.container.querySelector('[data-composer-stat="usage"]');
    // 整场 90 / 1000 = 9%；最近一次 90 / 100 = 90%。
    expect(usage?.textContent).toContain('整场命中 9%');
    expect(usage?.textContent).toContain('最近 90%');
    view.unmount();
  });

  it('用量拆不开时一个数都不画（不猜未命中桶）', () => {
    const rows: Row[] = [
      turn(1, 'start', 0),
      assistant(2, 1_000, 100, { inputTokens: 100, cacheReadTokens: 40, outputTokens: 20 } as never),
    ];
    const view = mount(<ChatStatsBar rows={rows} rowKeys={rows.map((row) => row.key)} />);
    expect(view.container.querySelector('[data-composer-stat="usage"]')).toBeNull();
    // 活动条还在：拆不开的是账，不是这一步的耗时。
    expect(view.container.textContent).toContain('1 步');
    view.unmount();
  });

  it('请求日志声明了策略时，画一枚只读的缓存账（悬停给全）', () => {
    const rows: Row[] = [
      turn(1, 'start', 0),
      context(2, {
        provider: '127.0.0.1:3425', cacheMode: 'automatic', cacheScope: 'shared',
        cacheRewrite: false, pruned: 1, prunedBytes: 128,
      }),
      assistant(3, 1_000, 100),
    ];
    const view = mount(<ChatStatsBar rows={rows} rowKeys={rows.map((row) => row.key)} />);
    const badge = view.container.querySelector('[data-chat-cache]');
    expect(badge?.textContent).toBe('缓存 自动/共享 · 裁剪 1 条');
    const title = badge?.getAttribute('title') ?? '';
    expect(title).toContain('禁止改写历史');
    expect(title).toContain('省 128 字节');
    expect(title).toContain('127.0.0.1:3425');
    view.unmount();
  });

  it('旧日志没有策略字段时不画徽标：不替它编一个策略', () => {
    const rows: Row[] = [
      turn(1, 'start', 0),
      context(2, { provider: 'api.openai.com' }),
      assistant(3, 1_000, 100),
    ];
    const view = mount(<ChatStatsBar rows={rows} rowKeys={rows.map((row) => row.key)} />);
    expect(view.container.querySelector('[data-chat-cache]')).toBeNull();
    // 活动条照旧，缺的是策略事实，不是整条统计。
    expect(view.container.textContent).toContain('1 步');
    view.unmount();
  });

  it('新事件推进同一个 rows 数组时统计会跟着变（新鲜度靠 rowKeys）', () => {
    const rows: Row[] = [turn(1, 'start', 0), assistant(2, 1_000, 100)];
    const view = mount(<ChatStatsBar rows={rows} rowKeys={['a']} />);
    expect(view.container.textContent).toContain('1 步');
    rows.push(turn(2, 'start', 2_000), assistant(4, 3_000, 100));
    view.rerender(<ChatStatsBar rows={rows} rowKeys={['a', 'b', 'c']} />);
    expect(view.container.textContent).toContain('2 步');
    view.unmount();
  });
});
