import { describe, expect, it } from 'vitest';
import type { Row, ToolRow } from '../transcript/rows';
import { latestPlan, planCounts, planFromArgs } from './plan';

function toolRow(overrides: Partial<ToolRow> = {}): ToolRow {
  return {
    key: `tool:${String(overrides.seq ?? 1)}`,
    seq: 1,
    ts: 1_700_000_000_000,
    kind: 'tool',
    callId: 'c1',
    tool: 'todo_write',
    args: { items: [] },
    truncated: false,
    done: false,
    ...overrides,
  };
}

describe('planFromArgs', () => {
  it('reads the complete list and trims text', () => {
    expect(
      planFromArgs({
        items: [
          { text: ' 读代码 ', status: 'completed' },
          { text: '写测试', status: 'in_progress' },
          { text: '跑回归 ', status: 'pending' },
        ],
      }),
    ).toEqual([
      { text: '读代码', status: 'completed' },
      { text: '写测试', status: 'in_progress' },
      { text: '跑回归', status: 'pending' },
    ]);
  });

  it('drops malformed items instead of guessing a status', () => {
    expect(
      planFromArgs({
        items: [
          { text: 'ok', status: 'pending' },
          { text: '', status: 'pending' },
          { text: 'bad status', status: 'doing' },
          null,
          'nope',
        ],
      }),
    ).toEqual([{ text: 'ok', status: 'pending' }]);
  });

  it('returns an empty list for anything that is not an items array', () => {
    expect(planFromArgs({ items: {} })).toEqual([]);
    expect(planFromArgs({ items: [] })).toEqual([]);
    expect(planFromArgs(null)).toEqual([]);
  });
});

describe('latestPlan', () => {
  it('uses the newest readable plan', () => {
    const rows: Row[] = [
      toolRow({ seq: 3, args: { items: [{ text: 'first', status: 'pending' }] } }),
      toolRow({ seq: 7, args: { items: [{ text: 'latest', status: 'in_progress' }] } }),
    ];
    expect(latestPlan(rows)).toEqual({
      items: [{ text: 'latest', status: 'in_progress' }],
      seq: 7,
    });
  });

  it('skips a failed newest call and keeps the last accepted plan', () => {
    const rows: Row[] = [
      toolRow({ seq: 4, args: { items: [{ text: 'kept', status: 'pending' }] } }),
      toolRow({
        seq: 6,
        ok: false,
        errorCode: 'bad_args',
        args: { items: [{ text: 'rejected', status: 'pending' }] },
      }),
    ];
    expect(latestPlan(rows)).toEqual({
      items: [{ text: 'kept', status: 'pending' }],
      seq: 4,
    });
  });

  it('ignores unrelated tools and unreadable calls', () => {
    const rows: Row[] = [
      toolRow({ seq: 1, tool: 'fs_read' }),
      toolRow({ seq: 2, args: { items: [] } }),
      toolRow({ seq: 3, args: { items: { nope: true } } }),
    ];
    expect(latestPlan(rows)).toBeNull();
  });
});

describe('planCounts', () => {
  it('counts every status', () => {
    expect(
      planCounts([
        { text: 'a', status: 'completed' },
        { text: 'b', status: 'completed' },
        { text: 'c', status: 'in_progress' },
        { text: 'd', status: 'pending' },
      ]),
    ).toEqual({ pending: 1, in_progress: 1, completed: 2 });
  });
});
