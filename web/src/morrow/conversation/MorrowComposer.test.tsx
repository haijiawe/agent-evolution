
// 输入区的两条行为：模式/权限 chip 跟着模型走，slash 命令不发到服务端。
//
// MorrowComposer 是**强制受控**的（value 必填），所以测试要自己持有草稿：
// 直接对 textarea dispatchEvent 改不动它的值，只有 onChange 回到外层 state
// 才真的进入下一帧。
import { useState } from 'react';
import type { JSX } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { MorrowComposer, type MorrowComposerProps } from './MorrowComposer';
import { interact, mount, typeInto, waitFor } from '../../test/render';

function Harness(props: Omit<MorrowComposerProps, 'value' | 'onChange'>): JSX.Element {
  const [draft, setDraft] = useState('');
  return <MorrowComposer {...props} value={draft} onChange={setDraft} />;
}

function base(overrides: Partial<Omit<MorrowComposerProps, 'value' | 'onChange'>> = {}) {
  return {
    onSend: () => Promise.resolve(true),
    onStop: () => Promise.resolve(true),
    disabled: false,
    running: false,
    model: 'deepseek-v4',
    mode: '默认',
    permission: '每次询问',
    ...overrides,
  };
}

describe('MorrowComposer', () => {
  it('shows the mode and permission the model supplies', () => {
    const view = mount(<Harness {...base({ mode: '计划', permission: '每次询问' })} />);
    const chips = Array.from(view.container.querySelectorAll('.composer-chip')).map((node) => node.textContent);
    expect(chips).toEqual(['计划', '每次询问']);
    view.unmount();
  });

  it('does not send a slash command to the server', async () => {
    const onSend = vi.fn(() => Promise.resolve(true));
    const view = mount(<Harness {...base({ onSend })} />);
    const input = view.container.querySelector<HTMLTextAreaElement>('.composer-input');
    if (input === null) throw new Error('missing input');
    typeInto(input, '/help');
    await waitFor(() => view.container.querySelector('form') !== null);
    interact(() => view.container.querySelector('form')?.requestSubmit());
    await waitFor(() => view.container.querySelector('.composer-notice') !== null);
    expect(onSend).not.toHaveBeenCalled();
    view.unmount();
  });

  it('sends an ordinary line to onSend', async () => {
    const onSend = vi.fn((text: string) => Promise.resolve(text !== ''));
    const view = mount(<Harness {...base({ onSend })} />);
    const input = view.container.querySelector<HTMLTextAreaElement>('.composer-input');
    if (input === null) throw new Error('missing input');
    typeInto(input, '你好');
    interact(() => view.container.querySelector('form')?.requestSubmit());
    await waitFor(() => onSend.mock.calls.length > 0);
    // 外壳只透传文本：附件列表与 plan 标志是 Agent Evolution composer 的概念。
    expect(onSend.mock.calls[0]?.[0]).toBe('你好');
    view.unmount();
  });
});
