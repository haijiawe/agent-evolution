// 统计条真的画出数字，且没数字时不占位。
import { describe, expect, it } from 'vitest';
import { mount } from '../test/render';
import { ChatStatsBar } from './ChatStatsBar';
import type { Row } from '../state/rows';

function turn(turnNumber: number, phase: 'start' | 'end', ts: number): Row {
  return { kind: 'turn', key: `turn:${String(turnNumber)}:${phase}`, seq: ts, ts, turn: turnNumber, phase };
}

function assistant(seq: number, ts: number, durationMs: number, usage?: Row extends { usage?: infer U } ? U : never): Row {
  return {
    kind: 'assistant', key: `assistant:${String(seq)}`, seq, ts, text: 'ok', streaming: false, durationMs,
    ...(usage === undefined ? {} : { usage }),
  } as Row;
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
