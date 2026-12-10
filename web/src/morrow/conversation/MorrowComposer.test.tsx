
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

  it('opens the live model catalogue and switches the chosen id', async () => {
    const onLoadModels = vi.fn(async () => ({
      ok: true,
      provider: 'openai',
      account: '',
      status: 200,
      latencyMs: 3,
      models: [
        {
          id: 'deepseek-v4',
          name: 'DeepSeek V4',
          contextWindowTokens: 1_000_000,
          maxOutputTokens: 128_000,
          reasoning: true,
          reasoningEfforts: ['low', 'high'],
          capabilities: ['tools', 'reasoning'],
          configured: true,
        },
        {
          id: 'glm-5.3-flash',
          name: 'GLM 5.3 Flash',
          contextWindowTokens: 200_000,
          maxOutputTokens: 32_000,
          reasoning: false,
          reasoningEfforts: [],
          capabilities: ['tools'],
          configured: false,
        },
      ],
      truncated: false,
      message: 'ok',
    }));
    const onSelectModel = vi.fn(async (model: string) => ({
      model,
      runtime: true,
      message: `已切换到 ${model}`,
    }));
    const view = mount(
      <Harness {...base({ onLoadModels, onSelectModel })} />,
    );
    const trigger = view.container.querySelector<HTMLButtonElement>(
      '[data-testid="morrow-model-picker"]',
    );
    if (trigger === null) throw new Error('missing model picker');
    interact(() => trigger.click());
    await waitFor(
      () => view.container.querySelector('[data-testid="morrow-model-option-glm-5.3-flash"]') !== null,
    );
    const option = view.container.querySelector<HTMLButtonElement>(
      '[data-testid="morrow-model-option-glm-5.3-flash"]',
    );
    if (option === null) throw new Error('missing model option');
    interact(() => option.click());
    await waitFor(() => onSelectModel.mock.calls.length > 0);
    expect(onSelectModel).toHaveBeenCalledWith('glm-5.3-flash');
    expect(onLoadModels).toHaveBeenCalledTimes(1);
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

  it('changes the reasoning level from the composer without a restart', async () => {
    const onSelectEffort = vi.fn(async (level: string) => ({
      model: 'deepseek-v4',
      effort: level,
      applied: true,
      message: `思考强度已改为 ${level}；下一条消息生效`,
    }));
    const view = mount(
      <Harness {...base({ effort: 'medium', effortSupported: true, onSelectEffort })} />,
    );
    const select = view.container.querySelector<HTMLSelectElement>(
      '[data-testid="composer-effort"]',
    );
    if (select === null) throw new Error('missing effort select');
    expect(select.value).toBe('medium');
    expect(Array.from(select.options).map((option) => option.value)).toEqual([
      '',
      'minimal',
      'low',
      'medium',
      'high',
    ]);
    interact(() => {
      select.value = 'high';
      select.dispatchEvent(new Event('change', { bubbles: true }));
    });
    await waitFor(() => onSelectEffort.mock.calls.length > 0);
    expect(onSelectEffort).toHaveBeenCalledWith('high');
    view.unmount();
  });

  it('does not render the effort control on a wire without the field', () => {
    const view = mount(
      <Harness
        {...base({
          effortSupported: false,
          onSelectEffort: vi.fn(async () => ({
            model: 'deepseek-v4',
            effort: '',
            applied: true,
            message: 'ok',
          })),
        })}
      />,
    );
    expect(view.container.querySelector('[data-testid="composer-effort"]')).toBeNull();
    view.unmount();
  });

  it('routes the host path with the plan flag and attachments', async () => {
    const onSend = vi.fn(() => Promise.resolve(true));
    const onSendRich = vi.fn(() => Promise.resolve(true));
    const view = mount(<Harness {...base({ onSend, onSendRich })} />);
    const plan = view.container.querySelector<HTMLButtonElement>('.mo-composer-action');
    if (plan === null) throw new Error('missing plan toggle');
    interact(() => plan.click());
    const input = view.container.querySelector<HTMLTextAreaElement>('.composer-input');
    if (input === null) throw new Error('missing input');
    typeInto(input, '按计划走');
    interact(() => view.container.querySelector('form')?.requestSubmit());
    await waitFor(() => onSendRich.mock.calls.length > 0);
    const call = onSendRich.mock.calls[0] as unknown as [string, unknown[], boolean];
    expect(call[0]).toBe('按计划走');
    expect(call[1]).toEqual([]);
    expect(call[2]).toBe(true);
    expect(onSend).not.toHaveBeenCalled();
    view.unmount();
  });
});
