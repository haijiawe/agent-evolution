// 设置页（阶段四）：外观、过程可见性、模型与线路、工作台、能力、沙箱与审批、环境诊断、搜索索引、关于。
//
// 几条测试是「钉钉子」而不是「记快照」：
//   * 字号三行必须可以改，改了要调 themeStore().setFontSize、要落盘、要写到
//     <html> 的 --agent-evolution-font-size-* 上——否则放了控件却改不动像素，就是在骗人。
//   * 沙箱那一节里不许有任何能改策略的控件。这是安全边界，不是外观偏好，所以用
//     遍历整节 DOM 的方式断言，而不是去点某几个按钮。
//   * 版本读不到时是「—」，不是协议版本号，也不是空。
//
// CSS 在 jsdom 里不生效（vite 只把 .css 映射成空模块），所以这里不测量像素；
// 像素那一半由 web/src/styles/base/typography.css 的选择器负责，文件名与选择器清单
// 在那一节里也写在屏幕上了。
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { SettingsPage } from './SettingsPage';
import {
  DEFAULT_FONT_SIZE,
  FONT_SIZE_VARS,
  THEME_STORAGE_KEY,
  applyTheme,
  themeStore,
} from '../../state/preferences/theme';
import { PREFERENCES_STORAGE_KEY, preferencesStore } from '../../state/preferences/preferences';
import { setLocale } from '../../i18n';
import type { WorkbenchInfo } from '../../api/core/types';
import { interact, mount, waitFor, type Mounted } from '../../test/render';

let live: Mounted | null = null;
const stubs: Array<() => void> = [];

beforeEach(() => {
  themeStore().reset();
  preferencesStore().reset();
});

afterEach(() => {
  live?.unmount();
  live = null;
  while (stubs.length > 0) {
    const restore = stubs.pop();
    restore?.();
  }
  vi.restoreAllMocks();
  themeStore().reset();
  preferencesStore().reset();
  void setLocale('zh');
  localStorage.clear();
});

/** 装上 /healthz 与 /api/control/capabilities.ts 的假应答。返回调用计数，测试用来验证重试。 */
function stubServer(
  options: {
    health?: () => Promise<Response>;
    capabilities?: () => Promise<Response>;
    providers?: () => Promise<Response>;
  } = {},
): { calls: string[] } {
  const calls: string[] = [];
  const original = globalThis.fetch;
  globalThis.fetch = ((input: RequestInfo | URL) => {
    const url = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
    calls.push(url);
    if (url.includes('/healthz')) {
      return options.health === undefined
        ? Promise.resolve(jsonResponse({ status: 'ok', protocol: 1, version: '0.4.0', uptimeMs: 1 }))
        : options.health();
    }
    if (url.includes('/api/control/capabilities.ts')) {
      return options.capabilities === undefined
        ? Promise.resolve(jsonResponse({ skills: [{ name: 'office', detail: '文档读写', active: true }] }))
        : options.capabilities();
    }
    if (url.includes('/api/providers/providers.ts')) {
      return options.providers === undefined
        ? Promise.resolve(
            jsonResponse({
              available: true,
              provider: 'anthropic',
              label: 'Claude subscription',
              model: 'claude-sonnet-4',
              api: 'anthropic',
              endpoint: 'api.anthropic.com',
              auth: 'oauth',
              credential: 'token-file',
              lines: [],
              fallback: [],
            }),
          )
        : options.providers();
    }
    return Promise.resolve(jsonResponse({}));
  }) as typeof fetch;
  stubs.push(() => {
    globalThis.fetch = original;
  });
  return { calls };
}

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });
}

function button(container: HTMLElement, testId: string): HTMLButtonElement {
  const element = container.querySelector<HTMLButtonElement>(`[data-testid="${testId}"]`);
  if (element === null) throw new Error('missing ' + testId);
  return element;
}

function pack(partial: Partial<WorkbenchInfo> & { slug: string }): WorkbenchInfo {
  return {
    name: partial.slug,
    description: '一句描述',
    emoji: '🧰',
    dock: 'files',
    tabs: ['editor'],
    tools: ['fs_read'],
    deny: [],
    skills: [],
    experts: [],
    builtin: true,
    path: 'D:\\agent-evolution\\workbenches\\' + partial.slug + '.md',
    ...partial,
  };
}

describe('SettingsPage appearance', () => {
  it('checks the saved preference and leaves the other two unchecked', async () => {
    stubServer();
    live = mount(<SettingsPage onBack={() => undefined} />);
    const { container } = live;
    // 两条读（能力、版本）是异步的：先等它们落地再断言，否则请求回来时的 setState
    // 会落到 act() 外面，在 stderr 里留警告并掩盖下一个真问题。
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);
    expect(button(container, 'theme-system').getAttribute('aria-checked')).toBe('true');
    expect(button(container, 'theme-light').getAttribute('aria-checked')).toBe('false');
    expect(button(container, 'theme-dark').getAttribute('aria-checked')).toBe('false');
  });

  it('picking dark writes the attribute and persists the preference', async () => {
    stubServer();
    live = mount(<SettingsPage onBack={() => undefined} />);
    const { container } = live;
    // 两条读（能力、版本）是异步的：先等它们落地再断言，否则请求回来时的 setState
    // 会落到 act() 外面，在 stderr 里留警告并掩盖下一个真问题。
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);
    interact(() => {
      button(container, 'theme-dark').click();
    });
    expect(document.documentElement.dataset.theme).toBe('dark');
    expect(themeStore().get().preference).toBe('dark');
    expect(localStorage.getItem(THEME_STORAGE_KEY)).not.toBeNull();
    expect(button(container, 'theme-dark').getAttribute('aria-checked')).toBe('true');
  });

  it('the three font rows are enabled and show the current px next to the default', async () => {
    stubServer();
    live = mount(<SettingsPage onBack={() => undefined} />);
    const { container } = live;
    // 两条读（能力、版本）是异步的：先等它们落地再断言，否则请求回来时的 setState
    // 会落到 act() 外面，在 stderr 里留警告并掩盖下一个真问题。
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);
    for (const role of ['text', 'code', 'terminal']) {
      const input = container.querySelector<HTMLInputElement>(`[data-testid="font-${role}"]`);
      expect(input).not.toBeNull();
      expect(input?.disabled).toBe(false);
      expect(input?.readOnly).toBe(false);
      expect(input?.min).toBe('10');
      expect(input?.max).toBe('22');
      expect(container.querySelector(`[data-testid="font-slider-${role}"]`)).not.toBeNull();
      expect(container.querySelector(`[data-testid="font-value-${role}"]`)?.textContent).toBe(
        String(themeStore().get().fontSizes[role as 'text' | 'code' | 'terminal']),
      );
    }
    // 那一节不再说「还没接进组件」——那句话现在是假的。
    expect(container.textContent ?? '').not.toContain('字号还没接进组件');
  });

  it('the English font rows end with an English period, not a Chinese full stop', async () => {
    // The English table is a dynamic chunk now, so switching is async.
    await setLocale('en');
    stubServer();
    live = mount(<SettingsPage onBack={() => undefined} />);
    const { container } = live;
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);
    const row = container.querySelector('[data-testid="font-row-text"]');
    expect(row?.textContent ?? '').toContain('Currently 14px, default 14px.');
    // 「default 14px。」是这轮真机截图抓到的：句子由中文词条拼成，句号却是
    // 组件里写死的全角字符，英文界面也会带上它。
    expect(row?.textContent ?? '').not.toContain('。');
  });

  it('typing a new size calls setFontSize, persists it, and reaches the <html> variable', async () => {
    stubServer();
    applyTheme(themeStore().get(), { document });
    const spies: Array<ReturnType<typeof vi.spyOn>> = [];
    const store = themeStore();
    spies.push(vi.spyOn(store, 'setFontSize'));
    live = mount(<SettingsPage onBack={() => undefined} />);
    const { container } = live;
    // 两条读（能力、版本）是异步的：先等它们落地再断言，否则请求回来时的 setState
    // 会落到 act() 外面，在 stderr 里留警告并掩盖下一个真问题。
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);

    const input = container.querySelector<HTMLInputElement>('[data-testid="font-text"]');
    if (input === null) throw new Error('missing font-text');
    interact(() => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
      setter?.call(input, '18');
      input.dispatchEvent(new Event('input', { bubbles: true }));
    });

    expect(spies[0]).toHaveBeenCalledWith('text', 18);
    expect(themeStore().get().fontSizes.text).toBe(18);
    const saved = JSON.parse(localStorage.getItem(THEME_STORAGE_KEY) ?? '{}') as {
      fontSizes?: { text?: number };
    };
    expect(saved.fontSizes?.text).toBe(18);
    // main.tsx 的启动 store 订阅的是同一个实例，所以变量真的落到了 <html> 上。
    expect(document.documentElement.style.getPropertyValue(FONT_SIZE_VARS.text)).toBe('18px');
    expect(container.querySelector('[data-testid="font-value-text"]')?.textContent).toBe('18');
  });

  it('the slider works too, and clamps to 10..22', async () => {
    stubServer();
    live = mount(<SettingsPage onBack={() => undefined} />);
    const { container } = live;
    // 两条读（能力、版本）是异步的：先等它们落地再断言，否则请求回来时的 setState
    // 会落到 act() 外面，在 stderr 里留警告并掩盖下一个真问题。
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);
    const slider = container.querySelector<HTMLInputElement>('[data-testid="font-slider-code"]');
    if (slider === null) throw new Error('missing font-slider-code');
    interact(() => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
      setter?.call(slider, '15');
      slider.dispatchEvent(new Event('input', { bubbles: true }));
    });
    expect(themeStore().get().fontSizes.code).toBe(15);

    const input = container.querySelector<HTMLInputElement>('[data-testid="font-terminal"]');
    if (input === null) throw new Error('missing font-terminal');
    interact(() => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
      setter?.call(input, '99');
      input.dispatchEvent(new Event('input', { bubbles: true }));
    });
    expect(themeStore().get().fontSizes.terminal).toBe(22);
  });

  it('a per-row reset puts that role back to its own default', async () => {
    stubServer();
    themeStore().setFontSize('code', 20);
    live = mount(<SettingsPage onBack={() => undefined} />);
    const { container } = live;
    // 两条读（能力、版本）是异步的：先等它们落地再断言，否则请求回来时的 setState
    // 会落到 act() 外面，在 stderr 里留警告并掩盖下一个真问题。
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);
    expect(button(container, 'font-reset-code').disabled).toBe(false);
    interact(() => {
      button(container, 'font-reset-code').click();
    });
    // 代码角色的默认是 11px，不是正文的 14px。
    expect(themeStore().get().fontSizes.code).toBe(11);
    expect(button(container, 'font-reset-code').disabled).toBe(true);
  });

  it('the global reset returns to system and every default size', async () => {
    stubServer();
    live = mount(<SettingsPage onBack={() => undefined} />);
    const { container } = live;
    // 两条读（能力、版本）是异步的：先等它们落地再断言，否则请求回来时的 setState
    // 会落到 act() 外面，在 stderr 里留警告并掩盖下一个真问题。
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);
    interact(() => {
      button(container, 'theme-dark').click();
    });
    // 直接打到 store 上（模拟别处改了字号），要包在 act 里，React 才能把这一帧提交掉；
    // 否则 setState 落到 act() 外面，会在别处冒出一个 act 警告。
    interact(() => {
      themeStore().setFontSize('text', 20);
    });
    interact(() => {
      button(container, 'settings-reset').click();
    });
    expect(themeStore().get().preference).toBe('system');
    expect(themeStore().get().fontSizes.text).toBe(DEFAULT_FONT_SIZE);
    expect(button(container, 'theme-system').getAttribute('aria-checked')).toBe('true');
    const input = container.querySelector<HTMLInputElement>('[data-testid="font-text"]');
    expect(input?.value).toBe(String(DEFAULT_FONT_SIZE));
  });
});

describe('SettingsPage section tabs', () => {
  it('shows only the selected panel and keeps the tab state in sync', async () => {
    stubServer();
    live = mount(<SettingsPage onBack={() => undefined} />);
    const { container } = live;
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);
    const nav = container.querySelector<HTMLElement>('[data-testid="settings-nav"]');
    expect(nav?.getAttribute('role')).toBe('tablist');
    const appearanceTab = button(container, 'settings-nav-appearance');
    const processTab = button(container, 'settings-nav-process');
    expect(appearanceTab.getAttribute('aria-selected')).toBe('true');
    expect(processTab.getAttribute('aria-selected')).toBe('false');
    expect(container.querySelector('#settings-appearance')?.hasAttribute('hidden')).toBe(false);
    expect(container.querySelector('#settings-process')?.hasAttribute('hidden')).toBe(true);

    interact(() => {
      processTab.click();
    });

    expect(processTab.getAttribute('aria-selected')).toBe('true');
    expect(appearanceTab.getAttribute('aria-selected')).toBe('false');
    expect(container.querySelector('#settings-appearance')?.hasAttribute('hidden')).toBe(true);
    expect(container.querySelector('#settings-process')?.hasAttribute('hidden')).toBe(false);
  });

  it('moves with arrow keys, Home and End, and keeps focus on the tab', async () => {
    stubServer();
    live = mount(<SettingsPage onBack={() => undefined} />);
    const { container } = live;
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);
    const nav = container.querySelector<HTMLElement>('[data-testid="settings-nav"]');
    if (nav === null) throw new Error('missing settings nav');

    interact(() => {
      nav.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }));
    });
    expect(button(container, 'settings-nav-process').getAttribute('aria-selected')).toBe('true');
    expect(document.activeElement?.id).toBe('settings-tab-process');

    interact(() => {
      nav.dispatchEvent(new KeyboardEvent('keydown', { key: 'End', bubbles: true }));
    });
    expect(button(container, 'settings-nav-about').getAttribute('aria-selected')).toBe('true');
    expect(container.querySelector('#settings-about')?.hasAttribute('hidden')).toBe(false);

    interact(() => {
      nav.dispatchEvent(new KeyboardEvent('keydown', { key: 'Home', bubbles: true }));
    });
    expect(button(container, 'settings-nav-appearance').getAttribute('aria-selected')).toBe('true');
    expect(container.querySelector('#settings-appearance')?.hasAttribute('hidden')).toBe(false);
  });
});

describe('SettingsPage model line', () => {
  it('reads the provider snapshot only after the section is opened', async () => {
    const server = stubServer();
    live = mount(<SettingsPage onBack={() => undefined} />);
    const { container } = live;
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);
    expect(server.calls.some((url) => url.includes('/api/providers/providers.ts'))).toBe(false);

    interact(() => {
      button(container, 'settings-nav-provider').click();
    });
    await waitFor(() => container.querySelector('[data-testid="settings-provider"]') !== null);
    expect(server.calls.some((url) => url.includes('/api/providers/providers.ts'))).toBe(true);
    expect(container.textContent).toContain('Claude subscription');
    expect(container.textContent).toContain('api.anthropic.com');
    expect(container.textContent).toContain('令牌文件');
  });
});

describe('SettingsPage dialog', () => {
  it('renders a modal dialog with close and done actions', async () => {
    stubServer();
    const onBack = vi.fn();
    const trigger = document.createElement('button');
    trigger.textContent = 'open settings';
    document.body.append(trigger);
    trigger.focus();
    live = mount(<SettingsPage onBack={onBack} />);
    const { container } = live;
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);

    const dialog = container.querySelector<HTMLElement>('[role="dialog"]');
    expect(dialog?.getAttribute('aria-modal')).toBe('true');
    expect(dialog?.getAttribute('aria-labelledby')).toBe('settings-dialog-title');
    expect(container.querySelector('#settings-dialog-title')?.textContent).toBe('设置');
    expect(button(container, 'settings-close').getAttribute('aria-label')).toBe('关闭');
    expect(document.activeElement?.id).toBe('settings-tab-appearance');

    interact(() => {
      button(container, 'settings-close').click();
    });
    expect(onBack).toHaveBeenCalledTimes(1);

    interact(() => {
      button(container, 'settings-done').click();
    });
    expect(onBack).toHaveBeenCalledTimes(2);

    live.unmount();
    live = null;
    expect(document.activeElement).toBe(trigger);
    trigger.remove();
  });

  it('closes on Escape and on the backdrop, but not on a click inside the dialog', async () => {
    stubServer();
    const onBack = vi.fn();
    live = mount(<SettingsPage onBack={onBack} />);
    const { container } = live;
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);

    const layer = container.querySelector<HTMLElement>('[data-testid="settings-page"]');
    const dialog = container.querySelector<HTMLElement>('[role="dialog"]');
    if (layer === null || dialog === null) throw new Error('missing settings dialog');
    interact(() => {
      dialog.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }));
    });
    expect(onBack).not.toHaveBeenCalled();

    interact(() => {
      layer.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }));
    });
    expect(onBack).toHaveBeenCalledTimes(1);

    interact(() => {
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
    });
    expect(onBack).toHaveBeenCalledTimes(2);
  });
});

describe('SettingsPage process detail', () => {
  it('renders three cards that say what each actually shows, with standard checked', async () => {
    stubServer();
    live = mount(<SettingsPage onBack={() => undefined} />);
    const { container } = live;
    // 两条读（能力、版本）是异步的：先等它们落地再断言，否则请求回来时的 setState
    // 会落到 act() 外面，在 stderr 里留警告并掩盖下一个真问题。
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);
    expect(button(container, 'process-standard').getAttribute('aria-checked')).toBe('true');
    expect(button(container, 'process-brief').getAttribute('aria-checked')).toBe('false');
    const text = container.textContent ?? '';
    expect(text).toContain('只留对话正文');
    expect(text).toContain('轮结束页脚');
    expect(text).toContain('全部摊开');
  });

  it('picking a card calls setProcess, persists it, and moves the highlight', async () => {
    stubServer();
    const spy = vi.spyOn(preferencesStore(), 'setProcess');
    live = mount(<SettingsPage onBack={() => undefined} />);
    const { container } = live;
    // 两条读（能力、版本）是异步的：先等它们落地再断言，否则请求回来时的 setState
    // 会落到 act() 外面，在 stderr 里留警告并掩盖下一个真问题。
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);
    interact(() => {
      button(container, 'process-verbose').click();
    });
    expect(spy).toHaveBeenCalledWith('verbose');
    expect(preferencesStore().getSnapshot().process).toBe('verbose');
    expect(JSON.parse(localStorage.getItem(PREFERENCES_STORAGE_KEY) ?? '{}')).toEqual({ process: 'verbose' });
    expect(button(container, 'process-verbose').getAttribute('aria-checked')).toBe('true');
    expect(button(container, 'process-standard').getAttribute('aria-checked')).toBe('false');
  });
});

describe('SettingsPage workbenches', () => {
  it('lists builtin and custom packs with slug, dock, tabs, tool count and deny', async () => {
    stubServer();
    live = mount(
      <SettingsPage
        onBack={() => undefined}
        packs={[
          pack({ slug: 'general', name: '通用', emoji: '🧭', tools: ['*'], deny: ['shell'] }),
          pack({
            slug: 'writing',
            name: '写作',
            builtin: false,
            emoji: '✍️',
            dock: 'manuscript',
            tabs: ['editor', 'preview'],
            tools: ['fs_read', 'fs_write'],
            deny: [],
          }),
        ]}
      />,
    );
    const { container } = live;
    // 两条读（能力、版本）是异步的：先等它们落地再断言，否则请求回来时的 setState
    // 会落到 act() 外面，在 stderr 里留警告并掩盖下一个真问题。
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);
    const cards = [...container.querySelectorAll('[data-testid="settings-pack"]')];
    expect(cards.length).toBe(2);
    expect(cards[0]?.getAttribute('data-slug')).toBe('general');
    expect(cards[0]?.textContent).toContain('通用');
    expect(cards[0]?.textContent).toContain('全部内置工具（*）');
    expect(cards[0]?.textContent).toContain('禁止 shell');
    expect(cards[0]?.querySelector('[data-testid="settings-pack-kind"]')?.textContent).toBe('内置');
    expect(cards[1]?.getAttribute('data-slug')).toBe('writing');
    expect(cards[1]?.textContent).toContain('manuscript');
    expect(cards[1]?.textContent).toContain('editor、preview');
    expect(cards[1]?.textContent).toContain('2 个：fs_read、fs_write');
    expect(cards[1]?.querySelector('[data-testid="settings-pack-kind"]')?.textContent).toBe('自定义');
    expect(container.textContent ?? '').toContain('提示词正文不在这里发布');
    expect(container.textContent ?? '').toContain('切换工作台在会话头部做');
    expect(container.textContent ?? '').toContain('这里是清单，不是开关');
    // 清单里的卡是 <article>，不是按钮：点它不会切换任何包。
    expect(container.querySelector('[data-testid="settings-packs"] button')).toBeNull();
  });

  it('says 还没读到清单 for an empty list instead of claiming the server has none', async () => {
    stubServer();
    live = mount(<SettingsPage onBack={() => undefined} packs={[]} />);
    const { container } = live;
    // 两条读（能力、版本）是异步的：先等它们落地再断言，否则请求回来时的 setState
    // 会落到 act() 外面，在 stderr 里留警告并掩盖下一个真问题。
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);
    // 传了 packs 就不读清单，但能力与版本两条读还在飞；等它们落地再断言，
    // 免得 setState 漏出 act() 警告。
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);
    const empty = container.querySelector('[data-testid="settings-packs-empty"]');
    expect(empty?.textContent).toContain('还没读到清单');
    // 空清单不等于「服务器上没有」——那句话只能在服务器真的答了零个时说。
    expect(container.textContent ?? '').not.toContain('这个服务器没有内置工作台');
  });

  it('draws an unreadable supplied list as a failure with a retry, not as an empty server', async () => {
    stubServer();
    let retried = 0;
    live = mount(
      <SettingsPage
        onBack={() => undefined}
        packs={[]}
        packsError="Failed to fetch"
        onRetryPacks={() => {
          retried += 1;
        }}
      />,
    );
    const { container } = live;
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);
    const box = container.querySelector('[data-testid="settings-packs-error"]');
    expect(box?.textContent).toContain('读不到工作台清单');
    expect(box?.textContent).toContain('Failed to fetch');
    // 空清单 + 原因不是「一个都没有」：不许出现那句话，也不许画空态。
    expect(container.textContent ?? '').not.toContain('这个服务器没有内置工作台');
    expect(container.querySelector('[data-testid="settings-packs-empty"]')).toBeNull();
    button(container, 'settings-packs-retry').click();
    expect(retried).toBe(1);
  });

  it('reads the catalog itself when packs are not passed, and offers a retry on failure', async () => {
    let attempt = 0;
    stubServer();
    const original = globalThis.fetch;
    globalThis.fetch = ((input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
      if (url.includes('/api/workspace/workbenches.ts')) {
        attempt += 1;
        return attempt === 1
          ? Promise.resolve(jsonResponse({ error: { code: 'boom', message: '磁盘读不出来' } }, 500))
          : Promise.resolve(jsonResponse({ workbenches: [pack({ slug: 'general', name: '通用' })] }));
      }
      return original(input, init);
    }) as typeof fetch;

    live = mount(<SettingsPage onBack={() => undefined} />);
    const { container } = live;
    // 两条读（能力、版本）是异步的：先等它们落地再断言，否则请求回来时的 setState
    // 会落到 act() 外面，在 stderr 里留警告并掩盖下一个真问题。
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);
    await waitFor(() => container.querySelector('[data-testid="settings-packs-error"]') !== null);
    expect(container.querySelector('[data-testid="settings-packs-error"]')?.textContent).toContain('磁盘读不出来');
    interact(() => {
      button(container, 'settings-packs-retry').click();
    });
    await waitFor(() => container.querySelectorAll('[data-testid="settings-pack"]').length === 1);
    expect(attempt).toBe(2);
    expect(container.querySelector('[data-testid="settings-pack"]')?.textContent).toContain('通用');
  });
});

describe('SettingsPage capabilities', () => {
  it('shows skills and experts from the report as read-only rows', async () => {
    stubServer({
      capabilities: () =>
        Promise.resolve(
          jsonResponse({
            skills: [{ name: 'office', detail: '文档读写', active: true }],
            experts: [{ name: 'reviewer', detail: '', active: false }],
          }),
        ),
    });
    live = mount(<SettingsPage onBack={() => undefined} />);
    const { container } = live;
    // 两条读（能力、版本）是异步的：先等它们落地再断言，否则请求回来时的 setState
    // 会落到 act() 外面，在 stderr 里留警告并掩盖下一个真问题。
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);
    await waitFor(() => container.querySelector('[data-testid="settings-capabilities"]') !== null);
    const skills = container.querySelector('[data-testid="settings-skills"]');
    expect(skills?.textContent).toContain('office');
    expect(skills?.textContent).toContain('已提供');
    const experts = container.querySelector('[data-testid="settings-experts"]');
    expect(experts?.textContent).toContain('reviewer');
    expect(experts?.textContent).toContain('未提供');
    // 只读：这一节里没有 input，只有一个重试以外的按钮也不存在。
    expect(container.querySelector('[data-testid="settings-capabilities"] input')).toBeNull();
  });

  it('says 读取中… while pending, then a failure with a retry — never an empty list', async () => {
    // 能力这一条读故意挂着不落地，才能停在「读取中」那一帧上看它写了什么。
    stubServer({ capabilities: () => new Promise<Response>(() => undefined) });
    live = mount(<SettingsPage onBack={() => undefined} />);
    const { container } = live;
    expect(container.querySelector('[data-testid="settings-capabilities-loading"]')?.textContent).toContain('读取中…');
    expect(container.querySelector('[data-testid="settings-capabilities"]')).toBeNull();
    live.unmount();

    // 换成必失败的服务器再挂一次：同一个组件此刻必须说「读不到」，而不是空着。
    stubServer({ capabilities: () => Promise.reject(new Error('连接被重置')) });
    live = mount(<SettingsPage onBack={() => undefined} />);
    const second = live.container;
    await waitFor(() => second.querySelector('[data-testid="settings-capabilities-error"]') !== null);
    expect(second.querySelector('[data-testid="settings-capabilities-error"]')?.textContent).toContain('连接被重置');
    expect(second.querySelector('[data-testid="settings-capabilities"]')).toBeNull();
    expect(second.querySelector('[data-testid="settings-capabilities-retry"]')).not.toBeNull();
  });

  it('says 未记录 for a group the report left empty', async () => {
    stubServer({ capabilities: () => Promise.resolve(jsonResponse({ skills: [], experts: [] })) });
    live = mount(<SettingsPage onBack={() => undefined} />);
    const { container } = live;
    // 两条读（能力、版本）是异步的：先等它们落地再断言，否则请求回来时的 setState
    // 会落到 act() 外面，在 stderr 里留警告并掩盖下一个真问题。
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);
    await waitFor(() => container.querySelector('[data-testid="settings-capabilities"]') !== null);
    expect(container.querySelector('[data-testid="settings-skills"]')?.textContent).toContain('未记录');
  });
});

describe('SettingsPage sandbox section', () => {
  it('has no control that could change the policy', async () => {
    stubServer();
    live = mount(<SettingsPage onBack={() => undefined} />);
    // 先等 /healthz 落地：请求回来时组件还会 setState，不等它就会以 act 警告的形式
    // 漂到下一个用例里去（那警告本身不是失败，但会掩盖真正的问题）。
    await waitFor(() => live !== null && live.container.querySelector('[data-testid="settings-version"]') !== null);
    const section = live.container.querySelector('[data-testid="settings-sandbox-readonly"]');
    if (section === null) throw new Error('missing sandbox section');
    expect(section.querySelectorAll('input, select, textarea, button, [contenteditable]').length).toBe(0);
    // 不是「没找到」，而是整节确实没有任何可交互元素。
    expect(section.querySelectorAll('[tabindex], [role="button"], [role="switch"], [role="slider"]').length).toBe(0);
  });

  it('explains that --sandbox and --approve decide, and why a switch would be a backdoor', async () => {
    stubServer();
    live = mount(<SettingsPage onBack={() => undefined} />);
    await waitFor(() => live !== null && live.container.querySelector('[data-testid="settings-version"]') !== null);
    const text = live.container.querySelector('[data-testid="settings-sandbox-readonly"]')?.textContent ?? '';
    expect(text).toContain('--sandbox');
    expect(text).toContain('--approve');
    expect(text).toContain('后门');
  });
});

describe('SettingsPage about', () => {
  it('shows the version /healthz reported', async () => {
    stubServer();
    live = mount(<SettingsPage onBack={() => undefined} />);
    const { container } = live;
    // 两条读（能力、版本）是异步的：先等它们落地再断言，否则请求回来时的 setState
    // 会落到 act() 外面，在 stderr 里留警告并掩盖下一个真问题。
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);
    expect(container.querySelector('[data-testid="settings-version"]')?.textContent).toContain('0.4.0');
  });

  it('shows 「—」 rather than inventing a version when /healthz fails', async () => {
    stubServer({ health: () => Promise.resolve(jsonResponse({}, 404)) });
    live = mount(<SettingsPage onBack={() => undefined} />);
    const { container } = live;
    // 两条读（能力、版本）是异步的：先等它们落地再断言，否则请求回来时的 setState
    // 会落到 act() 外面，在 stderr 里留警告并掩盖下一个真问题。
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);
    // 等的是「读完」，不是「文本以 — 开头」：读取中的那句话里也有一个破折号。
    await waitFor(() => container.querySelector('[data-testid="settings-version"]') !== null);
    expect(container.querySelector('[data-testid="settings-version"]')?.textContent).toContain('—');
    expect(container.textContent ?? '').not.toContain('0.4.0');
    expect(container.textContent ?? '').toContain('这个项目做什么');
  });
});