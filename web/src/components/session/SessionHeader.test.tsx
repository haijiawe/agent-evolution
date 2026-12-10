// SessionHeader 的判据。用 web/src/test/render.tsx 的 mount/interact。
//
// 契约里的每一条都在这里有一条对应：「未记录」不猜、四种状态词、右栏开关的
// aria-pressed 跟着 rightOpen、switching 时切换器禁用、拒绝理由原样显示。
// 页头高度由 header.css 的响应式规则决定，jsdom 不计算样式，所以这里只断言结构与回调。
import { describe, expect, it } from 'vitest';
import type { ReactElement } from 'react';
import type { WorkbenchInfo } from '../../api/core/protocol';
import { SessionHeader } from './SessionHeader';
import type { SessionHeaderProps, SessionHeaderStatus } from './SessionHeader';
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
];

function must<T extends Element>(root: ParentNode, selector: string): T {
  const found = root.querySelector<T>(selector);
  if (found === null) throw new Error(`找不到元素：${selector}`);
  return found;
}

function render(overrides: Partial<SessionHeaderProps> = {}) {
  const wentBack: number[] = [];
  const toggled: number[] = [];
  const switched: string[] = [];
  const opened: string[] = [];
  const base: SessionHeaderProps = {
    title: '整理会话头',
    status: 'live',
    workbench: 'general',
    packs: PACKS,
    model: 'deepseek-v4-flash',
    switching: false,
    switchError: null,
    rightOpen: false,
    onToggleRight: () => toggled.push(1),
    onSwitch: (slug) => switched.push(slug),
    onOpenSearch: () => opened.push('search'),
    onOpenDetails: () => opened.push('details'),
    onOpenMemory: () => opened.push('memory'),
    onOpenGoal: () => opened.push('goal'),
    onOpenSchedules: () => opened.push('schedules'),
    onOpenInbox: () => opened.push('inbox'),
    onOpenMaintenance: () => opened.push('maintenance'),
    onBack: () => wentBack.push(1),
  };
  const mounted = mount(<SessionHeader {...Object.assign({}, base, overrides)} />);
  function update(next: Partial<SessionHeaderProps>): void {
    const props: SessionHeaderProps = Object.assign({}, base, next);
    const element: ReactElement = <SessionHeader {...props} />;
    interact(() => {
      mounted.rerender(element);
    });
  }
  return { ...mounted, update, wentBack, toggled, switched, opened };
}

describe('SessionHeader', () => {
  it('渲染标题、模型名与返回按钮', () => {
    const view = render();
    const head = must<HTMLElement>(view.container, '[data-testid="session-header"]');
    expect(head.tagName).toBe('HEADER');
    expect(head.className).toContain('hs-head');
    expect(must<HTMLElement>(view.container, '[data-testid="session-header-title"]').textContent).toBe(
      '整理会话头',
    );
    expect(must<HTMLElement>(view.container, '[data-testid="session-header-model"]').textContent).toBe(
      'deepseek-v4-flash',
    );
    expect(must<HTMLElement>(view.container, '[data-testid="session-header-model"]').className).toContain(
      'hs-model',
    );
    const back = must<HTMLButtonElement>(head, '.hs-back');
    expect(back.getAttribute('aria-label')).toBe('返回会话列表');
    view.unmount();
  });

  it('groups navigation, title and workbench controls ahead of the session tools', () => {
    const view = render({
      onOpenDetails: () => undefined,
      onOpenInbox: () => undefined,
      onOpenMaintenance: () => undefined,
    });
    const heading = must<HTMLElement>(view.container, '.hs-heading');
    for (const selector of [
      '.hs-back', '[data-testid="session-header-title"]',
      '[data-testid="workbench-picker-button"]', '[data-testid="session-right-toggle"]',
    ]) {
      expect(heading.querySelector(selector)).not.toBeNull();
    }
    const tools = must<HTMLElement>(view.container, '.hs-tools');
    expect(heading.nextElementSibling?.contains(tools)).toBe(true);
    expect(tools.querySelectorAll('button')).toHaveLength(7);
    view.unmount();
  });

  it('模型名未记录时说的是未记录，不是留白', () => {
    const view = render({ model: '' });
    expect(must<HTMLElement>(view.container, '[data-testid="session-header-model"]').textContent).toBe(
      '未记录',
    );
    view.unmount();
  });

  it('四种连接状态各有自己的中文词', () => {
    const words: Array<[SessionHeaderStatus, string]> = [
      ['connecting', '连接中'],
      ['live', '在线'],
      ['resync', '重新同步中'],
      ['ended', '已结束'],
    ];
    const view = render();
    for (const [status, word] of words) {
      view.update({ status });
      const shown = must<HTMLElement>(view.container, '[data-testid="session-status"]');
      expect(shown.textContent).toBe(word);
      expect(shown.className).toContain(`hs-status-${status}`);
    }
    view.unmount();
  });

  it('workbench 为 null 时切换器写着未记录', () => {
    const view = render({ workbench: null });
    const button = must<HTMLButtonElement>(view.container, '[data-testid="workbench-picker-button"]');
    expect(button.textContent).toContain('未记录');
    view.unmount();
  });

  it('workbench 记着某个包时显示那个包的名字', () => {
    const view = render({ workbench: 'writing' });
    const button = must<HTMLButtonElement>(view.container, '[data-testid="workbench-picker-button"]');
    expect(button.textContent).toContain('写作');
    view.unmount();
  });

  it('右栏开关的 aria-pressed 跟着 rightOpen 走', () => {
    const view = render({ rightOpen: false });
    const toggle = must<HTMLButtonElement>(view.container, '[data-testid="session-right-toggle"]');
    expect(toggle.getAttribute('aria-pressed')).toBe('false');
    expect(toggle.getAttribute('title')).toBe('展开右栏');

    view.update({ rightOpen: true });
    const opened = must<HTMLButtonElement>(view.container, '[data-testid="session-right-toggle"]');
    expect(opened.getAttribute('aria-pressed')).toBe('true');
    expect(opened.getAttribute('title')).toBe('收起右栏');
    view.unmount();
  });

  it('点右栏开关与返回都回调一次', () => {
    const view = render();
    interact(() => {
      must<HTMLButtonElement>(view.container, '[data-testid="session-right-toggle"]').click();
    });
    interact(() => {
      const back = must<HTMLButtonElement>(view.container, '.hs-back');
      back.click();
    });
    expect(view.toggled).toHaveLength(1);
    expect(view.wentBack).toHaveLength(1);
    view.unmount();
  });

  it('七个工具入口各自回调，且没有入口时不画空按钮', () => {
    const view = render();
    interact(() => {
      for (const id of ['search', 'details', 'memory', 'goal', 'schedules', 'inbox', 'maintenance']) {
        must<HTMLButtonElement>(view.container, `[data-testid="session-open-${id}"]`).click();
      }
    });
    expect(view.opened).toEqual([
      'search', 'details', 'memory', 'goal', 'schedules', 'inbox', 'maintenance',
    ]);

    view.update({
      onOpenSearch: undefined,
      onOpenDetails: undefined,
      onOpenMemory: undefined,
      onOpenGoal: undefined,
      onOpenSchedules: undefined,
      onOpenInbox: undefined,
      onOpenMaintenance: undefined,
    });
    for (const id of ['search', 'details', 'memory', 'goal', 'schedules', 'inbox', 'maintenance']) {
      expect(view.container.querySelector(`[data-testid="session-open-${id}"]`)).toBeNull();
    }
    view.unmount();
  });

  it('有宿主回调时多一个工作台入口，并只回调一次', () => {
    const opened: string[] = [];
    const view = render({ onOpenHost: () => opened.push('host') });
    const tools = must<HTMLElement>(view.container, '.hs-tools');
    expect(tools.querySelectorAll('button')).toHaveLength(8);
    interact(() => {
      must<HTMLButtonElement>(view.container, '[data-testid="session-open-host"]').click();
    });
    expect(opened).toEqual(['host']);
    view.unmount();
  });

  it('switching 时切换器禁用', () => {
    const view = render({ switching: true });
    const button = must<HTMLButtonElement>(view.container, '[data-testid="workbench-picker-button"]');
    expect(button.disabled).toBe(true);
    interact(() => {
      button.click();
    });
    expect(view.container.querySelector('[role="listbox"]')).toBeNull();
    view.unmount();
  });

  it('拒绝切换的理由显示在头上', () => {
    const reason = '有一轮还在跑，它保持开始时的工具与提示词。';
    const view = render({ switchError: reason });
    const error = must<HTMLElement>(view.container, '[data-testid="workbench-picker-error"]');
    expect(error.textContent).toBe(reason);
    view.unmount();
  });

  it('切换器选中一项时把 slug 交给 onSwitch', () => {
    const view = render({ workbench: 'general' });
    interact(() => {
      must<HTMLButtonElement>(view.container, '[data-testid="workbench-picker-button"]').click();
    });
    interact(() => {
      must<HTMLElement>(view.container, '[data-testid="workbench-option-writing"]').click();
    });
    expect(view.switched).toEqual(['writing']);
    view.unmount();
  });

  it('详情还没读回来时，工作台与模型都写读取中', () => {
    const view = render({ workbench: null, model: '', loading: true });
    const picker = must<HTMLButtonElement>(view.container, '[data-testid="workbench-picker-button"]');
    const model = must<HTMLElement>(view.container, '[data-testid="session-header-model"]');
    expect(picker.textContent).toContain('读取中');
    expect(picker.disabled).toBe(true);
    expect(model.textContent).toBe('读取中…');
    view.unmount();
  });

  it('读回来之后，未记录仍然是未记录', () => {
    const view = render({ workbench: null, model: '', loading: false });
    const picker = must<HTMLButtonElement>(view.container, '[data-testid="workbench-picker-button"]');
    const model = must<HTMLElement>(view.container, '[data-testid="session-header-model"]');
    expect(picker.textContent).toContain('未记录');
    expect(picker.disabled).toBe(false);
    expect(model.textContent).toBe('未记录');
    view.unmount();
  });
});
