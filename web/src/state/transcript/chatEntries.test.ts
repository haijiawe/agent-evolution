import { beforeEach, describe, expect, it } from 'vitest';
import { chatFlow, entryForSeq, railItemsOf } from './chatEntries';
import type { Row, AssistantUsage } from './rows';

// 夹具的 seq 必须每个用例从 1 开始：断言里写的是绝对 seq（如 endSeq === 6），
// 若计数器跨用例累积，结果就取决于执行顺序（--sequence.shuffle 会暴露）。
let seq = 0;
beforeEach(() => {
  seq = 0;
});
function base(): { key: string; seq: number; ts: number } {
  seq += 1;
  return { key: `k:${String(seq)}`, seq, ts: 1_700_000_000_000 + seq * 1000 };
}

function assistant(text: string, usage?: AssistantUsage): Row {
  return { ...base(), kind: 'assistant', text, streaming: false, ...(usage === undefined ? {} : { usage }) } as Row;
}

function tool(name: string): Row {
  return {
    ...base(), kind: 'tool', callId: `c${String(seq)}`, tool: name,
    args: {}, truncated: false, done: true,
  } as Row;
}

function event(type: string): Row {
  return { ...base(), kind: 'event', type, payload: {}, folded: false } as Row;
}

function user(text: string): Row {
  return { ...base(), kind: 'user', text, attachments: 0, attachmentLabels: [] } as Row;
}

function turn(turnNo: number, phase: 'start' | 'end', reason?: string): Row {
  return { ...base(), kind: 'turn', turn: turnNo, phase, ...(reason === undefined ? {} : { reason }) } as Row;
}

describe('chatFlow', () => {
  it('把一轮里的工具与事件折成一条过程，回答单独成条', () => {
    const rows = [
      turn(1, 'start'),
      user('修一下'),
      tool('read'),
      tool('edit'),
      assistant('好了'),
      turn(1, 'end'),
    ];
    const { entries } = chatFlow(rows, 'standard');
    expect(entries.map((entry) => entry.kind)).toEqual(['row', 'process', 'row']);
    expect(entries[2]?.tail?.endSeq).toBe(6);
    const process = entries[1];
    if (process === undefined || process.kind !== 'process') throw new Error('expected process');
    expect(process.rows).toHaveLength(2);
    expect(process.turn).toBe(1);
    // standard 档把 turn/start 与 turn/end 收起，只算进 hidden。
    expect(entries[0]?.turn).toBe(1);
  });

  // 真机上读到的是八组「运行命令」，每组一次调用：标准档把 step/start、step/end、
  // llm/call 收起来了，而这些不可见的行当时也会 flush，把一轮的过程切成一片一片。
  // 读者要的是「这一轮干了什么」，所以不可见的行只记数、不打断正在攒的过程。
  it('这个档位看不见的行不会把同一条过程切碎', () => {
    const rows = [
      turn(1, 'start'),
      user('修一下'),
      event('step/start'),
      tool('fs_read'),
      event('step/end'),
      event('step/start'),
      tool('fs_edit'),
      event('step/end'),
      assistant('好了'),
      turn(1, 'end'),
    ];
    const { entries, hidden } = chatFlow(rows, 'standard');
    expect(entries.map((entry) => entry.kind)).toEqual(['row', 'process', 'row']);
    const process = entries[1];
    if (process === undefined || process.kind !== 'process') throw new Error('expected process');
    expect(process.rows.map((row) => (row.kind === 'tool' ? row.tool : row.kind))).toEqual(['fs_read', 'fs_edit']);
    // 四条结构/事件行仍然如实计数，只是不参与切组。
    expect(hidden).toBe(6);
  });

  it('模型决定调用工具的那一步（空正文）不画成回答，也不算回复', () => {
    const rows = [
      turn(1, 'start'),
      user('修一下'),
      { ...base(), kind: 'assistant', text: '', streaming: false, stopReason: 'tool_use' } as Row,
      tool('fs_write'),
      assistant('好了'),
      turn(1, 'end'),
    ];
    const { entries } = chatFlow(rows, 'standard');
    // 用户、过程、回答——空的那一步既不是回答，也不单独成条。
    expect(entries.map((entry) => entry.kind)).toEqual(['row', 'process', 'row']);
    const process = entries[1];
    if (process === undefined || process.kind !== 'process') throw new Error('expected process');
    expect(process.rows).toHaveLength(1);
    const tail = entries[2]?.tail;
    expect(tail?.replies).toBe(1);
    expect(tail?.toolCalls).toBe(1);
  });

  it('回合边界不合并：两轮各有一条过程', () => {
    const rows = [
      turn(1, 'start'), tool('read'), assistant('一'), turn(1, 'end'),
      turn(2, 'start'), tool('write'), assistant('二'), turn(2, 'end'),
    ];
    const { entries } = chatFlow(rows, 'standard');
    const processes = entries.filter((entry) => entry.kind === 'process');
    expect(processes).toHaveLength(2);
    expect(processes.map((entry) => entry.turn)).toEqual([1, 2]);
  });

  it('详细档保留 turn 行，且不把它们算成收起', () => {
    const rows = [turn(1, 'start'), user('嗨'), assistant('在'), turn(1, 'end')];
    const { entries, hidden } = chatFlow(rows, 'verbose');
    expect(entries.map((entry) => entry.kind)).toEqual(['row', 'row', 'row', 'row']);
    expect(hidden).toBe(0);
  });

  it('精简档把工具折起后不画过程条目，并把行数报给收起计数', () => {
    const rows = [turn(1, 'start'), user('嗨'), tool('read'), assistant('在'), turn(1, 'end')];
    const { entries, hidden } = chatFlow(rows, 'brief');
    expect(entries.every((entry) => entry.kind === 'row')).toBe(true);
    // 收起的是 turn/start、tool/call、turn/end 三行。
    expect(hidden).toBe(3);
  });

  it('过程 key 只由本轮第一条工具决定：追加工具不换 key', () => {
    const head = [turn(1, 'start'), tool('read')];
    const first = chatFlow(head, 'standard').entries;
    const second = chatFlow([...head, tool('edit')], 'standard').entries;
    const keyOf = (entries: typeof first): string => {
      const process = entries.find((entry) => entry.kind === 'process');
      return process === undefined ? '' : process.key;
    };
    expect(keyOf(first)).toBe(keyOf(second));
    expect(keyOf(first)).not.toBe('');
  });

  it('回合尾只挂在最后一轮的最后一条，并报回复数、耗时与用量', () => {
    const rows = [
      { ...base(), kind: 'turn', turn: 1, phase: 'start' } as Row,
      turn(1, 'start'),
      assistant('一', { inputTokens: 100, outputTokens: 20 }),
      assistant('二', { inputTokens: 50, outputTokens: 10 }),
      tool('read'),
      turn(1, 'end'),
    ];
    const { entries } = chatFlow(rows, 'standard');
    const withTail = entries.filter((entry) => entry.tail !== undefined);
    expect(withTail).toHaveLength(1);
    const last = withTail[0];
    expect(last?.kind).toBe('process');
    expect(last?.tail?.replies).toBe(2);
    expect(last?.tail?.toolCalls).toBe(1);
    expect(last?.tail?.inputTokens).toBe(150);
    expect(last?.tail?.outputTokens).toBe(30);
    expect(last?.tail?.durationMs).toBeGreaterThan(0);
  });

  it('回合尾把用量拆成三个桶：未命中、命中、写入分别累加', () => {
    const rows = [
      turn(1, 'start'),
      assistant('一', { uncachedInputTokens: 60, cacheReadTokens: 40, outputTokens: 20 }),
      assistant('二', { uncachedInputTokens: 10, cacheWriteTokens: 5, outputTokens: 7 }),
      turn(1, 'end'),
    ];
    const { entries } = chatFlow(rows, 'standard');
    const tail = entries.find((entry) => entry.tail !== undefined)?.tail;
    expect(tail?.uncachedInputTokens).toBe(70);
    expect(tail?.cacheReadTokens).toBe(40);
    expect(tail?.cacheWriteTokens).toBe(5);
    expect(tail?.outputTokens).toBe(27);
  });

  it('没有缓存可命中时，inputTokens 就是未命中桶', () => {
    const rows = [turn(1, 'start'), assistant('一', { inputTokens: 100, outputTokens: 20 }), turn(1, 'end')];
    const { entries } = chatFlow(rows, 'standard');
    const tail = entries.find((entry) => entry.tail !== undefined)?.tail;
    expect(tail?.uncachedInputTokens).toBe(100);
    expect(tail?.cacheReadTokens).toBeUndefined();
  });

  it('老日志里 inputTokens 带着缓存桶时，这一轮一个桶都不报（拆不开会撒谎）', () => {
    const rows = [
      turn(1, 'start'),
      assistant('一', { inputTokens: 100, cacheReadTokens: 40, outputTokens: 20 }),
      turn(1, 'end'),
    ];
    const { entries } = chatFlow(rows, 'standard');
    const tail = entries.find((entry) => entry.tail !== undefined)?.tail;
    expect(tail?.inputTokens).toBe(100);
    expect(tail?.uncachedInputTokens).toBeUndefined();
    expect(tail?.cacheReadTokens).toBeUndefined();
  });

  it('一轮还没结束时不算耗时（没有 turn/end 就不编一个数）', () => {
    const rows = [turn(1, 'start'), assistant('跑着呢'), tool('bash')];
    const { entries } = chatFlow(rows, 'standard');
    const last = entries[entries.length - 1];
    expect(last?.tail?.durationMs).toBeUndefined();
    if (last?.kind === 'process') expect(last.running).toBe(true);
  });

  it('回合轨每轮一个刻度，锚在那一轮的第一条，预览取问与最后一句答', () => {
    const rows = [
      turn(1, 'start'),
      user('第一问'),
      assistant('第一答'),
      turn(1, 'end'),
      turn(2, 'start'),
      user('第二问'),
      assistant('第二答'),
      turn(2, 'end'),
    ];
    const { entries } = chatFlow(rows, 'standard');
    const rail = railItemsOf(entries);
    expect(rail.map((item) => item.turn)).toEqual([1, 2]);
    // 锚必须是条目里真实存在的 key，否则点击时查不到下标、滚不动。
    const keys = new Set(entries.map((entry) => entry.key));
    for (const item of rail) expect(keys.has(item.key)).toBe(true);
    expect(rail[0]?.prompt).toBe('第一问');
    expect(rail[0]?.response).toBe('第一答');
    expect(rail[1]?.response).toBe('第二答');
  });

  it('回合轨不给没轮次的行编一个轮号', () => {
    // 会话级的行（会话开始、压缩块）turn 是 null：给它们一个刻度，点下去
    // 只会滚到一个不属于任何一轮的位置。
    const rows = [event('session/start'), turn(1, 'start'), assistant('只有一轮回答')];
    const { entries } = chatFlow(rows, 'standard');
    const rail = railItemsOf(entries);
    expect(rail).toHaveLength(1);
    expect(rail[0]?.turn).toBe(1);
  });

  it('预览压平换行并截断，长回答不会把浮层撑爆', () => {
    const long = 'x'.repeat(400);
    const rows = [turn(1, 'start'), user('多行\n问题'), assistant(long)];
    const { entries } = chatFlow(rows, 'standard');
    const rail = railItemsOf(entries);
    expect(rail[0]?.prompt).toBe('多行 问题');
    expect(rail[0]?.response.endsWith('…')).toBe(true);
    expect((rail[0]?.response.length ?? 0)).toBeLessThanOrEqual(161);
  });

  it('没有用量的回答不报 0 token', () => {
    const rows = [turn(1, 'start'), assistant('没有用量'), turn(1, 'end')];
    const { entries } = chatFlow(rows, 'standard');
    const entry = entries[0];
    expect(entry?.tail?.inputTokens).toBeUndefined();
    expect(entry?.tail?.outputTokens).toBeUndefined();
  });

  describe('entryForSeq', () => {
    it('用户消息精确落到它自己的条目', () => {
      const rows = [turn(1, 'start'), user('第一问'), assistant('第一答'), turn(1, 'end')];
      const { entries } = chatFlow(rows, 'standard');
      const found = entryForSeq(entries, 2, 1);
      expect(found?.kind).toBe('row');
      expect(found?.key).toBe(entries[0]?.key);
    });

    it('工具行的 seq 落到包含它的过程条目', () => {
      const rows = [turn(1, 'start'), user('修一下'), tool('read'), tool('edit'), assistant('好了')];
      const { entries } = chatFlow(rows, 'standard');
      const process = entries[1];
      if (process === undefined || process.kind !== 'process') throw new Error('expected process');
      const toolSeq = process.rows[0]?.seq ?? 0;
      expect(entryForSeq(entries, toolSeq, 1)?.key).toBe(process.key);
    });

    it('标准档没画出来的 step 行退回同一轮的过程条目', () => {
      const rows = [turn(1, 'start'), user('修一下'), event('step/start'), tool('read'), event('step/end')];
      const { entries } = chatFlow(rows, 'standard');
      const hidden = entries[1];
      if (hidden === undefined || hidden.kind !== 'process') throw new Error('expected process');
      // step/start 的 seq 是 3，标准档不单独画它。
      expect(entryForSeq(entries, 3, 1)?.key).toBe(hidden.key);
    });

    it('没有任何可见行时如实返回 undefined，而不是编一个位置', () => {
      const rows = [turn(1, 'start'), event('step/start'), event('step/end'), turn(1, 'end')];
      const { entries } = chatFlow(rows, 'standard');
      expect(entryForSeq(entries, 2, 1)).toBeUndefined();
    });
  });
});
