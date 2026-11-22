// ChatViewHost：DSH 的容器能不能真的把我们的一行行画出来，并且跟着新事件更新。
// 这两件事在真机上分别是「消息不显示」和「流式不动」，都是致命回归，所以钉住。
import { describe, expect, it } from 'vitest';
import { mount } from '../test/render';
import { ChatViewHost } from './ChatViewHost';
import type { Row } from '../state/rows';

function userRow(seq: number, text: string): Row {
  // 只喂渲染链路真正读的字段；UserRow 的附件两张表这里用不上，用 unknown 过桥。
  return { kind: 'user', key: `user:${String(seq)}`, seq, ts: seq, turn: 1, text, blocks: [{ kind: 'text', text }] } as unknown as Row;
}

function assistantRow(seq: number, text: string): Row {
  return {
    kind: 'assistant', key: `assistant:${String(seq)}`, seq, ts: seq, turn: 1, text, streaming: false,
  } as unknown as Row;
}

function host(rows: Row[], emptyHint?: string) {
  return (
    <ChatViewHost
      sessionId="s_test"
      rows={rows}
      rowKeys={rows.map((row) => row.key)}
      running={false}
      connecting={false}
      cwd="D:/demo"
      {...emptyHint === undefined ? {} : { emptyHint }}
    />
  );
}

describe('ChatViewHost', () => {
  it('把行画进 DSH 的滚动列，并带上插槽锚点', () => {
    const rows = [userRow(1, '船新版本'), assistantRow(2, '收到')];
    const view = mount(host(rows));
    const text = view.container.textContent ?? '';
    expect(text).toContain('船新版本');
    expect(text).toContain('收到');
    // 没有这层锚点，ChatView.module.css 的间距与动效规则全部不命中。
    expect(view.container.querySelector('[data-slot="conversation.chat.flow"]')).not.toBeNull();
    expect(view.container.querySelector('[data-chat-flow]')).not.toBeNull();
    expect(view.container.querySelectorAll('[data-chat-flow-key]').length).toBe(2);
    view.unmount();
  });

  it('追加一条后重新渲染，新内容真的进了已经挂着的座位', () => {
    const rows = [userRow(1, '第一句')];
    const view = mount(host(rows));
    expect(view.container.textContent ?? '').not.toContain('第二句');
    const next = [...rows, assistantRow(2, '第二句')];
    view.rerender(host(next));
    expect(view.container.textContent ?? '').toContain('第二句');
    view.unmount();
  });

  it('空列表时说话，而不是一片黑；给了提示语就用它', () => {
    const plain = mount(host([]));
    expect(plain.container.textContent ?? '').toContain('还没有事件');
    plain.unmount();
    const hinted = mount(host([], '正在等待第一个事件…'));
    expect(hinted.container.textContent ?? '').toContain('正在等待第一个事件');
    hinted.unmount();
  });

  it('有事件但还没有消息时说的是「还没人说话」，不是「档位藏了内容」', () => {
    const rows = [{ kind: 'event', key: 'evt:1', seq: 1, ts: 0, type: 'session/start', payload: {}, folded: true } as Row];
    const view = mount(host(rows));
    expect(view.container.textContent ?? '').toContain('这个会话还没有消息');
    view.unmount();
  });
});
