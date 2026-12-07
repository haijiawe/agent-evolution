
// assistant 正文的 Markdown 块：本树原来把整段文本塞进一个 <p>，代码块与标题
// 都会变成字面量。这些用例钉住「真的按块渲染」，而不是钉住某段文案。
import { describe, expect, it } from 'vitest';
import { MorrowConversation } from './MorrowConversation';
import { demoModel } from '../shared/demo';
import { interact, mount } from '../../test/render';
import type { MorrowShellModel } from '../shared/types';

function modelWith(messages: MorrowShellModel['messages']): MorrowShellModel {
  return { ...demoModel('demo-morrow'), messages };
}

describe('MorrowConversation markdown', () => {
  it('renders a fenced block as <pre>, not as literal backticks', () => {
    const view = mount(
      <MorrowConversation model={modelWith([{ kind: 'assistant', id: 'a1', text: '看这段：\n\n```css\n.x { color: red }\n```\n' }])} />,
    );
    const pre = view.container.querySelector('.mo-md-code');
    expect(pre).not.toBeNull();
    expect(pre?.textContent).toContain('.x { color: red }');
    // 反引号不许作为字面量出现在正文里。
    expect(view.container.textContent ?? '').not.toContain('```');
    view.unmount();
  });

  it('renders a heading as a heading element', () => {
    const view = mount(
      <MorrowConversation model={modelWith([{ kind: 'assistant', id: 'a2', text: '### 三个不变量\n\n正文' }])} />,
    );
    const heading = view.container.querySelector('h3.mo-md-heading');
    expect(heading?.textContent).toBe('三个不变量');
    view.unmount();
  });

  it('renders inline code and bold inside a paragraph', () => {
    const view = mount(
      <MorrowConversation model={modelWith([{ kind: 'assistant', id: 'a3', text: '用 `--gold` 而不是 **大面积** 铺色' }])} />,
    );
    expect(view.container.querySelector('code.mo-inline-code')?.textContent).toBe('--gold');
    expect(view.container.querySelector('strong')?.textContent).toBe('大面积');
    view.unmount();
  });

  it('keeps the streaming caret while the message is streaming', () => {
    const view = mount(
      <MorrowConversation model={modelWith([{ kind: 'assistant', id: 'a4', text: '正在写', streaming: true }])} />,
    );
    expect(view.container.querySelector('.mo-caret')).not.toBeNull();
    view.unmount();
  });

  it('folds a thinking row to one line and opens on click', () => {
    const view = mount(
      <MorrowConversation model={modelWith([{ kind: 'thinking', id: 't1', text: '先读 docs/18', done: true }])} />,
    );
    const head = view.container.querySelector<HTMLButtonElement>('.mo-thinking-head');
    if (head === null) throw new Error('missing thinking head');
    expect(head.getAttribute('aria-expanded')).toBe('false');
    expect(view.container.querySelector('.mo-thinking-body')).toBeNull();
    interact(() => head.click());
    expect(view.container.querySelector('.mo-thinking-body')?.textContent).toBe('先读 docs/18');
    view.unmount();
  });

  it('draws the plan row once, not per message', () => {
    const view = mount(<MorrowConversation model={demoModel('demo-morrow')} />);
    // 计划条在 shell 的 dock 里，对话流里不该重复画一份。
    expect(view.container.querySelectorAll('.mo-plan-inline').length).toBe(
      demoModel('demo-morrow').messages.filter((m) => m.kind === 'plan').length,
    );
    view.unmount();
  });
});
