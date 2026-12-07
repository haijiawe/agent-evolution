import { describe, expect, it, vi } from 'vitest';
import { ChatFlow, ChatFlowEntry, turnTailText } from './ChatFlow';
import { chatFlow } from '../../state/transcript/chatEntries';
import type { Row } from '../../state/transcript/rows';
import type { ProcessDetail } from '../../state/preferences/preferences';
import type { TurnChangeTurn } from '../../state/transcript/turnChanges';
import { interact, mount } from '../../test/render';

let seq = 0;
function base(): { key: string; seq: number; ts: number } {
  seq += 1;
  return { key: `k:${String(seq)}`, seq, ts: 1_700_000_000_000 + seq * 1000 };
}

function tool(name: string): Row {
  return {
    ...base(), kind: 'tool', callId: `c${String(seq)}`, tool: name,
    args: { path: 'src/main.rs' }, truncated: false, done: true, output: 'ok', ok: true,
  } as Row;
}

function assistant(text: string): Row {
  return { ...base(), kind: 'assistant', text, streaming: false } as Row;
}

function turn(turnNo: number, phase: 'start' | 'end'): Row {
  return { ...base(), kind: 'turn', turn: turnNo, phase } as Row;
}

function render(rows: readonly Row[], detail: ProcessDetail) {
  const { entries } = chatFlow(rows, detail);
  const mounted = mount(<ChatFlow entries={entries} detail={detail} />);
  return { mounted, container: mounted.container };
}

const headOf = (container: HTMLElement): HTMLButtonElement | null =>
  container.querySelector<HTMLButtonElement>('[data-step-process] button[aria-expanded]');

describe('ChatFlow', () => {
  it('助手气泡可以从该轮结束处分叉', () => {
    const rows = [turn(1, 'start'), assistant('这轮答案'), turn(1, 'end')];
    const { entries } = chatFlow(rows, 'standard');
    const assistantEntry = entries.find((entry) => entry.kind === 'row' && entry.row.kind === 'assistant');
    if (assistantEntry === undefined) throw new Error('expected an assistant entry');
    const onFork = vi.fn();
    const view = mount(
      <ChatFlowEntry entry={assistantEntry} detail="standard" entries={entries} onForkAt={onFork} />,
    );
    const branch = view.container.querySelector<HTMLButtonElement>('button[aria-label="从这里分支"]');
    expect(branch).not.toBeNull();
    interact(() => { branch?.click(); });
    expect(onFork).toHaveBeenCalledWith(assistantEntry.tail?.endSeq ?? rows[2]?.seq);
    view.unmount();
  });

  it('回合尾用 DSH 的 TurnTailNodeView 原件：带 data-turn-tail 与复制动作', () => {
    const rows = [turn(1, 'start'), tool('read'), assistant('好了'), assistant('第二句'), turn(1, 'end')];
    const { mounted, container } = render(rows, 'standard');
    const tail = container.querySelector('[data-turn-tail]');
    expect(tail).not.toBeNull();
    // 我们自己的那句小结挂在原件的宿主槽里（conversation.chat.turnTail）。
    expect(tail?.textContent).toContain('条回复');
    // 动作条也是原件画的：至少有一个按钮（复制）。
    expect((tail?.querySelectorAll('button') ?? []).length).toBeGreaterThan(0);
    mounted.unmount();
  });


  it('回合尾画出本轮改动，点击把轮号交给右栏', () => {
    const rows = [turn(1, 'start'), tool('edit'), assistant('好了'), turn(1, 'end')];
    const { entries } = chatFlow(rows, 'standard');
    const changes: TurnChangeTurn[] = [
      {
        turn: 1,
        added: 12,
        removed: 4,
        files: [
          { path: 'web/src/App.tsx', added: 9, removed: 2, ranges: [{ from: 3, to: 7 }], coarse: false, cut: false, writes: 1 },
          { path: 'web/src/styles/chat/chat.css', added: 3, removed: 2, ranges: [{ from: 9, to: 10 }], coarse: false, cut: false, writes: 1 },
        ],
      },
    ];
    const onOpen = vi.fn();
    const view = mount(
      <ChatFlow entries={entries} detail="standard" turnChanges={changes} onOpenChanges={onOpen} />,
    );
    const bar = view.container.querySelector('.chat-turn-change') as HTMLButtonElement;
    expect(bar).not.toBeNull();
    expect(bar.textContent).toContain('第 1 轮改动');
    expect(bar.textContent).toContain('2 个文件');
    expect(bar.textContent).toContain('+12');
    expect(bar.textContent).toContain('−4');
    expect(bar.textContent).toContain('web/src/App.tsx');
    interact(() => {
      bar.click();
    });
    expect(onOpen).toHaveBeenCalledWith(1);
    view.unmount();
  });

  it('标准档把工具折进 DSH 过程组：头收起，点开展开', () => {
    const rows = [turn(1, 'start'), tool('read'), tool('edit'), assistant('好了'), turn(1, 'end')];
    const { mounted, container } = render(rows, 'standard');
    const head = headOf(container);
    expect(head).not.toBeNull();
    expect(head?.getAttribute('aria-expanded')).toBe('false');
    // 标题由 DSH 的 processTitle 拼：两个活动用「、」连接，不带次数。
    expect(head?.textContent).toContain('读取文件');
    expect(head?.textContent).toContain('编辑文件');
    // 收起不等于不渲染：DSH 的原件把 body 留在树里，靠动效与高度收起来。
    // 我们的替身是 chat.css 里那条 data-step-process 规则，视觉上的收起由真机探针验。
    const body = container.querySelector('[data-step-process-body]');
    expect(body).not.toBeNull();
    expect(body?.querySelectorAll('.row-tool')).toHaveLength(2);
    interact(() => {
      head?.click();
    });
    expect(head?.getAttribute('aria-expanded')).toBe('true');
    mounted.unmount();
  });

  it('详细档不折过程组：工具行直接铺开，没有折叠头', () => {
    const rows = [turn(1, 'start'), tool('read'), assistant('好了'), turn(1, 'end')];
    const { mounted, container } = render(rows, 'verbose');
    expect(container.querySelector('[data-step-process]')).toBeNull();
    expect(container.querySelectorAll('.row-tool')).toHaveLength(1);
    mounted.unmount();
  });

  it('回合尾在标准档画成一行小字，精简档不画', () => {
    const rows = [turn(1, 'start'), assistant('好了'), tool('bash'), turn(1, 'end')];
    const standard = render(rows, 'standard');
    const tail = standard.container.querySelector('.chat-turn-tail');
    expect(tail?.textContent).toContain('1 条回复');
    expect(tail?.textContent).toContain('1 次工具调用');
    standard.mounted.unmount();
    const brief = render(rows, 'brief');
    expect(brief.container.querySelector('.chat-turn-tail')).toBeNull();
    brief.mounted.unmount();
  });

  it('只有事件行的过程不画折叠头，事件行直接铺开', () => {
    const event: Row = { ...base(), kind: 'event', type: 'session/start', label: '会话开始' } as unknown as Row;
    const rows = [event, turn(1, 'start'), assistant('好了'), turn(1, 'end')];
    const { mounted, container } = render(rows, 'verbose');
    expect(container.querySelector('[data-step-process]')).toBeNull();
    expect(container.querySelector('.row-event')).not.toBeNull();
    mounted.unmount();
  });

  it('回合尾文案只报有根据的部分：没有用量就不写 token', () => {
    expect(turnTailText({ replies: 2, toolCalls: 0 })).toBe('2 条回复');
    expect(turnTailText({ replies: 0, toolCalls: 1, durationMs: 12400, inputTokens: 800, outputTokens: 400 }))
      .toBe('1 次工具调用 · 12.4 秒 · 1.2k tokens');
    // 拆分过就按三个桶相加：命中的部分不能借 inputTokens 再数一遍。
    expect(turnTailText({ replies: 0, toolCalls: 0, uncachedInputTokens: 800, cacheReadTokens: 200, outputTokens: 400 }))
      .toBe('1.4k tokens');
    expect(turnTailText({ replies: 0, toolCalls: 0 })).toBe('');
  });
});
