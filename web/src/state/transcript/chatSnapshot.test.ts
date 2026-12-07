// ChatSnapshot：条目 → 节点。这里只测「形状与顺序是不是日志给的」，
// 不测渲染——渲染由 ChatViewHost 的用例覆盖。
import { describe, expect, it } from 'vitest';
import { chatSnapshotOf, sameSession } from './chatSnapshot';
import type { ChatEntry } from './chatEntries';
import type { Row } from './rows';
import type { SessionSnapshot } from '../../vendor/chat/contract/slots';

function userRow(seq: number, text: string, turn: number): Row {
  // 只喂 chatSnapshot 真正读的字段；UserRow 还有附件两张表，这里不需要，故用 unknown 过桥。
  return { kind: 'user', key: `user:${String(seq)}`, seq, ts: seq, turn, text, blocks: [{ kind: 'text', text }] } as unknown as Row;
}

function assistantRow(seq: number, turn: number): Row {
  return { kind: 'assistant', key: `assistant:${String(seq)}`, seq, ts: seq, turn, text: 'ok', streaming: false } as unknown as Row;
}

function rowEntry(row: Row, turn: number): ChatEntry {
  return { kind: 'row', key: row.key, row, turn, last: true };
}

describe('chatSnapshotOf', () => {
  it('一个条目一个节点，order 与锚点序号都来自条目', () => {
    const entries = [rowEntry(userRow(1, '你好', 1), 1), rowEntry(assistantRow(2, 1), 1)];
    const { snapshot, entries: byKey } = chatSnapshotOf(entries);
    expect(snapshot.order).toEqual(['user:1', 'assistant:2']);
    expect(snapshot.nodes.get('assistant:2')?.kind).toBe('entry');
    expect(snapshot.nodes.get('assistant:2')?.anchorSeq).toBe(2);
    // 渲染时要靠这张表把节点换回条目：key 丢了就只能回落到 JsonBlock。
    expect(byKey.get('user:1')?.key).toBe('user:1');
    expect(snapshot.nodes.values().length).toBe(2);
  });

  it('回合轨只给有提示词的回合，且指向那一条的 key', () => {
    const entries = [rowEntry(userRow(1, '第一轮', 1), 1), rowEntry(assistantRow(2, 1), 1)];
    const items = chatSnapshotOf(entries).snapshot.navigation.items();
    expect(items.length).toBe(1);
    expect(items[0]?.turn).toBe(1);
    expect(items[0]?.anchorKey).toBe('user:1');
    expect(items[0]?.prompt).toContain('第一轮');
  });

  it('空条目集：没有节点、没有回合，导航是空数组而不是 undefined', () => {
    const { snapshot } = chatSnapshotOf([]);
    expect(snapshot.order).toEqual([]);
    expect(snapshot.navigation.items()).toEqual([]);
    // 原件对 undefined 与 [] 的处理不同（前者会崩），所以这条要钉住：
    // 我们不认识任何回合，问一个不存在的回合也必须给空数组。
    expect(snapshot.locations.getTurn(1)).toEqual([]);
  });
});

describe('sameSession', () => {
  const base: SessionSnapshot = {
    running: false, openState: 'open', openError: null, hasMore: false, loadingOlder: false,
    historyLoadStatus: 'complete', historyWasPartial: false, pendingSubmissions: [],
  };

  it('逐字段比：换了运行态就是变了', () => {
    expect(sameSession(base, { ...base })).toBe(true);
    expect(sameSession(base, { ...base, running: true })).toBe(false);
  });

  it('pendingSubmissions 换了新数组但内容一样，仍算没变（避免每次提交都广播）', () => {
    expect(sameSession(base, { ...base, pendingSubmissions: [] })).toBe(true);
  });
});
