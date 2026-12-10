// The model field the landing composer and the classic composer share.
//
// What matters here is not markup but truth: the list must come from the live
// catalogue (never an invented one), a pick must reach `onChange` and — when the
// caller supplies a persist — the process, and an unreadable catalogue must
// degrade to a text field with a reason instead of a dead dropdown.
import { describe, expect, it, vi } from 'vitest';
import { ModelChip } from './ModelChip';
import type { ProviderCatalog, ProviderCatalogModel } from '../../api/providers/models';
import { flush, interact, mount } from '../../test/render';

function row(id: string, name: string, contextWindowTokens: number): ProviderCatalogModel {
  return { id, name, contextWindowTokens } as ProviderCatalogModel;
}

function catalog(models: ProviderCatalogModel[], ok = true, message = ''): ProviderCatalog {
  return { ok, provider: 'p', account: '', status: ok ? 200 : 0, latencyMs: 1, models, truncated: false, message };
}

function apiOf(reply: ProviderCatalog) {
  return {
    providerCatalog: vi.fn(() => Promise.resolve(reply)),
    selectModel: vi.fn((model: string) => Promise.resolve({ model, runtime: false, message: '' })),
    currentModel: vi.fn(() => Promise.resolve({ model: '', runtime: false })),
  };
}

function selectOf(container: HTMLElement): HTMLSelectElement {
  const element = container.querySelector('select');
  if (element === null) throw new Error('no select');
  return element;
}

describe('ModelChip', () => {
  it('lists the live catalogue and reports the pick', async () => {
    const api = apiOf(catalog([row('a/one', 'One', 128_000), row('a/two', 'Two', 1_048_576)]));
    const onChange = vi.fn();
    const persist = vi.fn((model: string) => Promise.resolve({ model }));
    const live = mount(
      <ModelChip api={api} value="" onChange={onChange} persist={persist} allowDefault />,
    );
    await flush();

    const select = selectOf(live.container);
    const labels = [...select.querySelectorAll('option')].map((option) => option.textContent ?? '');
    // 目录里的名字与窗口都要如实写出来：128K / 1M，而不是让用户背 id。
    expect(labels).toEqual(['默认模型', 'One · 128K', 'Two · 1M']);

    interact(() => {
      select.value = 'a/two';
      select.dispatchEvent(new Event('change', { bubbles: true }));
    });
    await flush();

    expect(onChange).toHaveBeenCalledWith('a/two');
    expect(persist).toHaveBeenCalledWith('a/two');
  });

  it('never asks the server to switch to the empty "default" row', async () => {
    const api = apiOf(catalog([row('a/one', 'One', 128_000)]));
    const onChange = vi.fn();
    const persist = vi.fn((model: string) => Promise.resolve({ model }));
    const live = mount(
      <ModelChip api={api} value="a/one" onChange={onChange} persist={persist} allowDefault />,
    );
    await flush();

    interact(() => {
      const select = selectOf(live.container);
      select.value = '';
      select.dispatchEvent(new Event('change', { bubbles: true }));
    });
    await flush();

    expect(onChange).toHaveBeenCalledWith('');
    expect(persist).not.toHaveBeenCalled();
  });

  it('puts back the model the process actually runs when a switch is refused', async () => {
    const api = apiOf(catalog([row('a/one', 'One', 128_000), row('a/two', 'Two', 64_000)]));
    api.selectModel.mockImplementation(() => Promise.reject(new Error('provider pinned')));
    api.currentModel.mockImplementation(() => Promise.resolve({ model: 'a/one', runtime: false, message: '' }));
    const picks: string[] = [];
    const live = mount(
      <ModelChip
        api={api}
        value="a/one"
        onChange={(next) => picks.push(next)}
        persist={(model) => api.selectModel(model).then((reply) => ({ model: reply.model }))}
      />,
    );
    await flush();

    interact(() => {
      const select = selectOf(live.container);
      select.value = 'a/two';
      select.dispatchEvent(new Event('change', { bubbles: true }));
    });
    await flush();
    await flush();

    // 先乐观地显示新选择，被拒绝后回到真值：控件不能显示一个下一回合不用的 id。
    expect(picks).toEqual(['a/two', 'a/one']);
    expect(live.container.querySelector('.model-chip-error')?.textContent).toContain('provider pinned');
  });

  it('degrades to a text field with a reason when the catalogue is unreadable', async () => {
    const api = apiOf(catalog([], false, '没有可用的上游线路'));
    const live = mount(<ModelChip api={api} value="x/y" />);
    await flush();

    const input = live.container.querySelector<HTMLInputElement>('input');
    expect(input?.value).toBe('x/y');
    expect(input?.title).toBe('没有可用的上游线路');
    expect(live.container.querySelector('button')?.textContent).toBe('重试');
  });
});
