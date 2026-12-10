// WorkbenchPicker 的判据。用 web/src/test/render.tsx 的 mount/interact
// （vitest + jsdom，没有 testing-library）。
//
// 这些用例守的是「不骗人」那三条：没记录的显示未记录、拒绝的理由原样给出、
// 切换在飞的时候不能点开第二个列表。
import { describe, expect, it } from 'vitest';
import type { WorkbenchInfo } from '../../api/core/protocol';
import { WorkbenchPicker } from './WorkbenchPicker';
import type { WorkbenchPickerProps } from './WorkbenchPicker';
import { interact, mount } from '../../test/render';

function pack(slug: string, name: string, description: string, emoji: string): WorkbenchInfo {
  return {
    slug,
    name,
    description,
    emoji,
    dock: 'right',
    tabs: [],
    tools: [],
    deny: [],
    skills: [],
    experts: [],
    builtin: false,
    path: `/packs/${slug}.md`,
  };
}

const PACKS: WorkbenchInfo[] = [
  pack('general', '通用', '不额外收窄工具的工作台', '🧭'),
  pack('writing', '写作', '只留读写与搜索', '✍️'),
  pack('code', '写码', '带终端与补丁工具', '🛠️'),
];

function must<T extends Element>(root: ParentNode, selector: string): T {
  const found = root.querySelector<T>(selector);
  if (found === null) throw new Error(`找不到元素：${selector}`);
  return found;
}

function render(overrides: Partial<WorkbenchPickerProps> = {}) {
  const picked: string[] = [];
  const base: WorkbenchPickerProps = {
    value: null,
    packs: PACKS,
    disabled: false,
    error: null,
    onPick: (slug) => picked.push(slug),
  };
  const props: WorkbenchPickerProps = Object.assign({}, base, overrides);
  const mounted = mount(<WorkbenchPicker {...props} />);
  return { ...mounted, picked };
}

describe('WorkbenchPicker', () => {
  it('显示当前工作台的包名', () => {
    const view = render({ value: 'writing' });
    const button = must<HTMLButtonElement>(view.container, '[data-testid="workbench-picker-button"]');
    expect(button.textContent).toContain('写作');
    expect(button.textContent).not.toContain('未记录');
    view.unmount();
  });

  it('value 为 null 时显示未记录，绝不猜成 general', () => {
    const view = render({ value: null });
    const button = must<HTMLButtonElement>(view.container, '[data-testid="workbench-picker-button"]');
    expect(button.textContent).toContain('未记录');
    // 「不猜」的证据：即使清单里有 general，也没被选中。
    expect(button.textContent).not.toContain('通用');
    expect(button.getAttribute('aria-expanded')).toBe('false');
    view.unmount();
  });

  it('value 为空串时同样显示未记录', () => {
    const view = render({ value: '' });
    const button = must<HTMLButtonElement>(view.container, '[data-testid="workbench-picker-button"]');
    expect(button.textContent).toContain('未记录');
    view.unmount();
  });

  it('打不开时不渲染 listbox', () => {
    const view = render({ value: 'general' });
    expect(view.container.querySelector('[role="listbox"]')).toBeNull();
    view.unmount();
  });

  it('点开后列出全部包，带名字与说明', () => {
    const view = render({ value: 'general' });
    interact(() => {
      must<HTMLButtonElement>(view.container, '[data-testid="workbench-picker-button"]').click();
    });
    const list = must<HTMLElement>(view.container, '[role="listbox"]');
    expect(list.querySelectorAll('[role="option"]')).toHaveLength(PACKS.length);
    expect(list.textContent).toContain('写作');
    expect(list.textContent).toContain('只留读写与搜索');
    expect(list.textContent).toContain('写码');
    view.unmount();
  });

  it('当前项被打上 aria-selected 与勾', () => {
    const view = render({ value: 'code' });
    interact(() => {
      must<HTMLButtonElement>(view.container, '[data-testid="workbench-picker-button"]').click();
    });
    const current = must<HTMLElement>(view.container, '[data-testid="workbench-option-code"]');
    expect(current.getAttribute('aria-selected')).toBe('true');
    expect(current.textContent).toContain('✓');
    const other = must<HTMLElement>(view.container, '[data-testid="workbench-option-writing"]');
    expect(other.getAttribute('aria-selected')).toBe('false');
    expect(other.textContent).not.toContain('✓');
    view.unmount();
  });

  it('选中一项时回调收到 slug 并关掉列表', () => {
    const view = render({ value: 'general' });
    interact(() => {
      must<HTMLButtonElement>(view.container, '[data-testid="workbench-picker-button"]').click();
    });
    interact(() => {
      must<HTMLElement>(view.container, '[data-testid="workbench-option-writing"]').click();
    });
    expect(view.picked).toEqual(['writing']);
    expect(view.container.querySelector('[role="listbox"]')).toBeNull();
    view.unmount();
  });

  it('disabled 时按钮禁用且点不开', () => {
    const view = render({ value: 'general', disabled: true });
    const button = must<HTMLButtonElement>(view.container, '[data-testid="workbench-picker-button"]');
    expect(button.disabled).toBe(true);
    interact(() => {
      button.click();
    });
    expect(view.container.querySelector('[role="listbox"]')).toBeNull();
    view.unmount();
  });

  it('error 原样显示在按钮下方', () => {
    const reason = '有一轮还在跑：它保持开始时的工具与提示词。';
    const view = render({ value: 'general', error: reason });
    const shown = must<HTMLElement>(view.container, '[data-testid="workbench-picker-error"]');
    expect(shown.textContent).toBe(reason);
    expect(shown.getAttribute('role')).toBe('alert');
    // 理由不该把列表顶开。
    expect(view.container.querySelector('[role="listbox"]')).toBeNull();
    view.unmount();
  });

  it('Escape 关掉列表', () => {
    const view = render({ value: 'general' });
    interact(() => {
      must<HTMLButtonElement>(view.container, '[data-testid="workbench-picker-button"]').click();
    });
    const list = must<HTMLElement>(view.container, '[role="listbox"]');
    interact(() => {
      list.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }));
    });
    expect(view.container.querySelector('[role="listbox"]')).toBeNull();
    view.unmount();
  });

  it('方向键移动焦点，Enter 选中的是移动后的那一项', () => {
    const view = render({ value: 'general' });
    interact(() => {
      must<HTMLButtonElement>(view.container, '[data-testid="workbench-picker-button"]').click();
    });
    // 打开时焦点落在当前项（general）。
    expect(document.activeElement).toBe(must(view.container, '[data-testid="workbench-option-general"]'));
    const list = must<HTMLElement>(view.container, '[role="listbox"]');
    interact(() => {
      list.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true, cancelable: true }));
    });
    expect(document.activeElement).toBe(must(view.container, '[data-testid="workbench-option-writing"]'));
    interact(() => {
      list.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));
    });
    expect(view.picked).toEqual(['writing']);
    view.unmount();
  });

  it('方向键在末尾绕回开头', () => {
    const view = render({ value: 'code' });
    interact(() => {
      must<HTMLButtonElement>(view.container, '[data-testid="workbench-picker-button"]').click();
    });
    const list = must<HTMLElement>(view.container, '[role="listbox"]');
    interact(() => {
      list.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true, cancelable: true }));
    });
    expect(document.activeElement).toBe(must(view.container, '[data-testid="workbench-option-general"]'));
    view.unmount();
  });

  it('点外面关掉列表', () => {
    const view = render({ value: 'general' });
    interact(() => {
      must<HTMLButtonElement>(view.container, '[data-testid="workbench-picker-button"]').click();
    });
    expect(view.container.querySelector('[role="listbox"]')).not.toBeNull();
    interact(() => {
      document.body.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }));
    });
    expect(view.container.querySelector('[role="listbox"]')).toBeNull();
    view.unmount();
  });

  it('日志指向一个已被删掉的包时，原样显示那个 slug', () => {
    const view = render({ value: 'gone-pack' });
    const button = must<HTMLButtonElement>(view.container, '[data-testid="workbench-picker-button"]');
    expect(button.textContent).toContain('gone-pack');
    view.unmount();
  });

  it('清单过滤后，当前内置包仍显示名字而不是 slug', () => {
    const view = render({ value: 'writing', packs: PACKS.slice(0, 1) });
    const button = must<HTMLButtonElement>(view.container, '[data-testid="workbench-picker-button"]');
    expect(button.textContent).toContain('写作');
    expect(button.textContent).not.toContain('writing');
    view.unmount();
  });

  it('清单为空时说没有可用的工作台', () => {
    const view = render({ value: null, packs: [] });
    interact(() => {
      must<HTMLButtonElement>(view.container, '[data-testid="workbench-picker-button"]').click();
    });
    const list = must<HTMLElement>(view.container, '[role="listbox"]');
    expect(list.textContent).toContain('没有可用的工作台');
    expect(list.querySelectorAll('[role="option"]')).toHaveLength(0);
    view.unmount();
  });

  it('详情还没读回来时写读取中，而不是断言未记录', () => {
    const view = render({ value: null, loading: true });
    const button = must<HTMLButtonElement>(view.container, '[data-testid="workbench-picker-button"]');
    expect(button.textContent).toContain('读取中');
    expect(button.textContent).not.toContain('未记录');
    expect(button.disabled).toBe(true);
    view.unmount();
  });

  it('已经有值时，读取中不许把已知的事实盖回去', () => {
    const view = render({ value: 'writing', loading: true });
    const button = must<HTMLButtonElement>(view.container, '[data-testid="workbench-picker-button"]');
    expect(button.textContent).toContain('写作');
    expect(button.textContent).not.toContain('读取中');
    expect(button.disabled).toBe(false);
    view.unmount();
  });
});
