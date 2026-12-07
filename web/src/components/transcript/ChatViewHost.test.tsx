// ChatViewHost：DSH 的容器能不能真的把我们的一行行画出来，并且跟着新事件更新。
// 这两件事在真机上分别是「消息不显示」和「流式不动」，都是致命回归，所以钉住。
import { describe, expect, it, vi } from 'vitest';
import { mount } from '../../test/render';
import { ChatViewHost } from './ChatViewHost';
import { Markdown } from '../ui/Markdown';
import { subscribeOpenInWorkbench } from '../../state/workspace/openInWorkbench';
import { readChatScroll, writeChatScroll } from '../../state/transcript/chatScroll';
import type { Row } from '../../state/transcript/rows';
import type { TurnChangeTurn } from '../../state/transcript/turnChanges';

function userRow(seq: number, text: string): Row {
  // 只喂渲染链路真正读的字段；UserRow 的附件两张表这里用不上，用 unknown 过桥。
  return { kind: 'user', key: `user:${String(seq)}`, seq, ts: seq, turn: 1, text, blocks: [{ kind: 'text', text }] } as unknown as Row;
}

function assistantRow(seq: number, text: string): Row {
  return {
    kind: 'assistant', key: `assistant:${String(seq)}`, seq, ts: seq, turn: 1, text, streaming: false,
  } as unknown as Row;
}

function turnRow(seq: number, phase: 'start' | 'end'): Row {
  return { kind: 'turn', key: `turn:${String(seq)}`, seq, ts: seq, turn: 1, phase } as unknown as Row;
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

  it('把回合尾的改动摘要接到 DSH 的 TurnTail 宿主槽里', () => {
    const rows = [turnRow(1, 'start'), userRow(2, '改一下'), assistantRow(3, '好了'), turnRow(4, 'end')];
    const changes: TurnChangeTurn[] = [{
      turn: 1, added: 4, removed: 1,
      files: [{ path: 'src/main.ts', added: 4, removed: 1, ranges: [{ from: 1, to: 4 }], coarse: false, cut: false, writes: 1 }],
    }];
    const onOpen = vi.fn();
    const view = mount(
      <ChatViewHost
        sessionId="s_test"
        rows={rows}
        rowKeys={rows.map((row) => row.key)}
        running={false}
        connecting={false}
        cwd="D:/demo"
        turnChanges={changes}
        onOpenChanges={onOpen}
      />,
    );
    const bar = view.container.querySelector('.chat-turn-change') as HTMLButtonElement;
    expect(bar).not.toBeNull();
    expect(bar.textContent).toContain('第 1 轮改动');
    bar.click();
    expect(onOpen).toHaveBeenCalledWith(1);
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

  it('列里还没有内容时不挂 ChatView，免得它把存下的阅读位置当「贴底」抹掉', () => {
    const view = mount(host([]));
    // ChatView 一挂就会 restore()；空列时锚点找不到，它会按贴底结算并删掉读数。
    expect(view.container.querySelector('[data-chat-flow]')).toBeNull();
    view.unmount();
    const filled = mount(host([userRow(1, '有内容了')]));
    expect(filled.container.querySelector('[data-chat-flow]')).not.toBeNull();
    filled.unmount();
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

  it('正文里的相对路径链接点一下就交给右栏，没人接时只是普通文字', () => {
    // 助手行才走 Markdown；用户那句话是纯文本（这是既有行为）。
    const rows = [assistantRow(2, '改了 [main.rs](src/main.rs) 这一处')];
    const view = mount(host(rows));

    // 没有右栏订阅者：链接还是链接，但点了什么也不会发生（这是 repair 之前的
    // 行为，改成可点之后也不能假装成功了）。
    const inside = view.container.querySelector<HTMLAnchorElement>('a.md-file-link');
    // 有 ChatViewHost 的注册，所以它已经是可点链接；只是没人订阅时打开会落空。
    expect(inside).not.toBeNull();

    const seen: { sessionId: string; path: string }[] = [];
    const off = subscribeOpenInWorkbench('s_test', (request) => { seen.push({ sessionId: request.sessionId, path: request.path }); });
    inside?.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }));
    off();
    expect(seen).toEqual([{ sessionId: 's_test', path: 'src/main.rs' }]);
    view.unmount();
  });

  it('卸载之后不再占着那条钩子，正文里的路径退回纯文本', () => {
    const rows = [userRow(1, '改了 [main.rs](src/main.rs) 这一处')];
    const view = mount(host(rows));
    view.unmount();
    const plain = mount(<Markdown text={'改了 [main.rs](src/main.rs) 这一处'} />);
    expect(plain.container.querySelector('a.md-file-link')).toBeNull();
    expect(plain.container.textContent ?? '').toContain('main.rs');
    plain.unmount();
  });

  it('存下的锚点找不到时不把位置抹掉，而是重新锚一次', () => {
    // anchorTop 用极端值，确保在任何几何下都不会被判成「贴底」，于是 save(null)
    // 只可能来自「锚点丢了」这一条路径。真机上这条路径的后果是刷新后永远回到
    // 最新一条消息：那一刻内容还没长齐，raw scrollTop 被 clamp 到底部、
    // nearBottom 恒真，读者的位置就被当成「他按了回到底部」删掉。
    const saved = { anchorKey: 'evt:8', anchorTop: -100000, scrollTop: 260 };
    writeChatScroll('s_test', saved);
    expect(readChatScroll('s_test')).toEqual(saved);
    const rows = [userRow(1, '第一句'), assistantRow(2, '收到')];
    const view = mount(host(rows));
    view.unmount();
    const after = readChatScroll('s_test');
    // 记忆不能被抹掉；它可以让位给一次新的测量（jsdom 里所有盒子的位置都是 0，
    // 重新锚到第一行是这里唯一诚实的答案），但绝不能变成 null。
    expect(after).not.toBeNull();
    expect(['user:1', 'assistant:2']).toContain(after?.anchorKey);
  });
});


