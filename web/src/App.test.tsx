// Smoke test of the whole tree: the app mounts, reads the hash route, and
// renders the sidebar, the new-session page, a session screen and the settings
// page without a runtime error. jsdom has no layout and no matchMedia, so the
// transcript renders an empty window and the right dock is absent; the point
// here is wiring, not geometry (geometry lives in Transcript/AppFrame tests).
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { App } from './App';
import { interact, mount, waitFor } from './test/render';

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });
}

const session = {
  id: 'sess-1',
  createdAt: 1_700_000_000_000,
  updatedAt: 1_700_000_001_000,
  status: 'idle',
  lastSeq: 2,
  turns: 1,
  workspace: 'C:\\work\\repo',
  model: 'deepseek-v4',
};

function pack(slug: string, name: string, dock: string) {
  return {
    slug,
    name,
    description: name + '能力包',
    emoji: '▧',
    dock,
    tabs: dock === 'none' ? ['files', 'terminal'] : [dock],
    tools: ['*'],
    deny: [],
    skills: [],
    experts: [],
    builtin: true,
    path: 'workbenches/' + slug + '/WORKBENCH.md',
  };
}

beforeEach(() => {
  window.location.hash = '';
  vi.stubGlobal(
    'fetch',
    vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes('/healthz')) {
        return jsonResponse({ status: 'ok', protocol: 1, version: '0.4.0', uptimeMs: 1 });
      }
      if (url.includes('/api/workspace/workbenches.ts')) {
        return jsonResponse({
          workbenches: [pack('general', '通用', 'none'), pack('coding', '编程', 'files'), pack('writing', '写作', 'manuscript')],
        });
      }
      if (url.includes('/api/sessions/sess-1/events')) {
        return jsonResponse({
          sessionId: 'sess-1',
          from: 0,
          to: 2,
          lastSeq: 2,
          events: [
            { v: 1, seq: 1, id: 'e1', ts: 1_700_000_000_000, session: 'sess-1', type: 'user/message', payload: { text: 'hello' } },
            { v: 1, seq: 2, id: 'e2', ts: 1_700_000_001_000, session: 'sess-1', type: 'assistant/message', payload: { text: 'hi' } },
          ],
          nextAfter: 2,
        });
      }
      if (url.includes('/api/sessions/sess-1')) return jsonResponse(session);
      return jsonResponse({ sessions: [session] });
    }),
  );
});

afterEach(() => {
  vi.unstubAllGlobals();
  window.location.hash = '';
});

describe('App', () => {
  it('renders the sidebar and the new-session page from the API', async () => {
    const view = mount(<App baseUrl="" />);
    const rendered = () => view.container.textContent ?? '';
    await waitFor(() => rendered().includes('未命名会话') && rendered().includes('编程'));
    const text = rendered();
    // The sidebar replaced the old list screen: same rows, new column. A row
    // without a title says so in words; the log id stays in the data attribute
    // and the tooltip instead of becoming the visible headline.
    expect(text).toContain('新会话');
    expect(text).toContain('未命名会话');
    expect(view.container.querySelector('[data-session-id="sess-1"]')).not.toBeNull();
    // 分组标题现在只写项目名（最后一段）；完整路径退到 title 属性里，因为
    // 一列会话要回答的是「哪个项目」，不是「哪条盘符路径」。
    expect(text).toContain('repo');
    expect(view.container.querySelector('.nav-group-title')?.getAttribute('title')).toBe('C:\\work\\repo');
    // The cards come from GET /api/workspace/workbenches.ts, not from a hardcoded list.
    expect(text).toContain('通用');
    expect(text).toContain('写作');
    expect(view.container.querySelector('[data-testid="frame-sidebar"]')).not.toBeNull();
    expect(view.container.querySelector('[data-testid="frame-centre"]')).not.toBeNull();
    view.unmount();
  });

  it('shows the version /healthz reported in the sidebar', async () => {
    const view = mount(<App baseUrl="" />);
    await waitFor(
      () => view.container.querySelector('.nav-version')?.textContent === 'v0.4.0',
    );
    expect(view.container.querySelector('.nav-version')?.getAttribute('title')).toBe('版本 0.4.0');
    view.unmount();
  });

  it('routes #/s/<id> to the session screen', async () => {
    window.location.hash = '#/s/sess-1';
    const view = mount(<App baseUrl="" />);
    const rendered = () => view.container.textContent ?? '';
    await waitFor(() => rendered().includes('hello') && rendered().includes('序号'));
    const text = rendered();
    expect(text).toContain('hello');
    expect(text).toContain('hi');
    expect(text).toContain('序号');
    // This log records no workbench, so the picker says so. Guessing general
    // here would put a pack name on a session that never ran under one.
    expect(text).toContain('未记录');
    // jsdom has no matchMedia, so useWideLayout answers false: the dock is a
    // slide-over and is not mounted until the reader opens it.
    expect(view.container.querySelector('[data-testid="session-header-title"]')?.textContent).toBe('未命名会话');
    expect(view.container.querySelectorAll('[data-testid="session-right-toggle"]')).toHaveLength(1);
    expect(view.container.querySelector('.task-bar-action')).toBeNull();
    expect(view.container.querySelector('[data-testid="dock-panel"]')).toBeNull();
    view.unmount();
  });

  it('opens the dock as a slide-over when the three columns do not fit', async () => {
    window.location.hash = '#/s/sess-1';
    const view = mount(<App baseUrl="" />);
    const rendered = () => view.container.textContent ?? '';
    await waitFor(() => rendered().includes('hello') && rendered().includes('序号'));

    const toggle = view.container.querySelector<HTMLButtonElement>(
      '[data-testid="session-right-toggle"]',
    );
    expect(toggle).not.toBeNull();
    expect(toggle?.getAttribute('aria-pressed')).toBe('false');
    interact(() => toggle?.click());

    await waitFor(() => view.container.querySelector('[data-testid="dock-panel"]') !== null);
    const right = view.container.querySelector('[data-testid="frame-right"]') as HTMLElement;
    expect(right.className).toContain('frame-right-overlay');
    expect(right.getAttribute('data-right-open')).toBe('true');
    expect(view.container.querySelector('[data-testid="frame-right-mask"]')).not.toBeNull();

    const mask = view.container.querySelector<HTMLElement>('[data-testid="frame-right-mask"]');
    interact(() => mask?.click());
    await waitFor(() => {
      const current = view.container.querySelector('[data-testid="frame-right"]') as HTMLElement;
      return current.getAttribute('data-right-open') === 'false';
    });
    view.unmount();
  });

  it('routes #/morrow to the Morrow preview shell', async () => {
    window.location.hash = '#/morrow';
    const view = mount(<App baseUrl="" />);
    // The first visit pays Vite's cold transform of the whole lazy preview
    // chunk; under a loaded machine that alone took over the 2s default.
    await waitFor(() => view.container.querySelector('.morrow-root') !== null, 10_000);
    // 预览壳自绘整页：它不能被 AppFrame 的三栏再包一层。
    expect(view.container.querySelector('[data-testid="frame-sidebar"]')).toBeNull();
    const root = view.container.querySelector('.morrow-root');
    expect(root?.querySelector('.titlebar')).not.toBeNull();
    expect(root?.querySelector('.sidebar')).not.toBeNull();
    // demo fixture 的第一屏：左栏分组与那条完整会话的标题。
    expect(view.container.textContent).toContain('把 Morrow 的壳移植进 Agent Evolution');
    expect(view.container.textContent).toContain('临时');
    // 画布宽度来自模型，不是 CSS 常量。
    const track = root?.querySelector<HTMLElement>('.mo-canvas-track');
    expect(track?.style.width).toBe('360px');
    view.unmount();
  });

  it('leaves the preview for the new-session route', async () => {
    window.location.hash = '#/morrow';
    const view = mount(<App baseUrl="" />);
    await waitFor(() => view.container.querySelector('.morrow-root') !== null);
    const back = view.container.querySelector<HTMLButtonElement>('.mo-preview-bar .mo-link');
    if (back === null) throw new Error('missing leave button');
    interact(() => {
      back.click();
    });
    await waitFor(() => window.location.hash === '#/');
    await waitFor(() => view.container.querySelector('.morrow-root') === null);
    view.unmount();
  });

  it('routes #/settings to the settings page', async () => {
    window.location.hash = '#/settings';
    const view = mount(<App baseUrl="" />);
    await waitFor(() => view.container.querySelector('[data-testid="settings-page"]') !== null);
    const text = view.container.textContent ?? '';
    expect(text).toContain('外观');
    expect(text).toContain('跟随系统');
    view.unmount();
  });

  it('opens settings over the current session and returns to that session', async () => {
    window.location.hash = '#/s/sess-1';
    const view = mount(<App baseUrl="" />);
    const rendered = () => view.container.textContent ?? '';
    await waitFor(() => rendered().includes('hello'));

    const settingsButton = view.container.querySelector<HTMLButtonElement>('button.nav-action[title="设置"]');
    if (settingsButton === null) throw new Error('missing settings button');
    interact(() => {
      settingsButton.click();
    });
    await waitFor(() => window.location.hash === '#/settings' && view.container.querySelector('[data-testid="settings-page"]') !== null);
    // The dialog is an overlay: the session behind it is still mounted, not
    // replaced by a blank settings route.
    expect(rendered()).toContain('hello');

    interact(() => {
      const done = view.container.querySelector<HTMLButtonElement>('[data-testid="settings-done"]');
      if (done === null) throw new Error('missing done button');
      done.click();
    });
    await waitFor(() => window.location.hash === '#/s/sess-1');
    expect(view.container.querySelector('[data-testid="settings-page"]')).toBeNull();
    expect(rendered()).toContain('hello');
    view.unmount();
  });

  it('Alt+N leaves a session for the new-session page', async () => {
    window.location.hash = '#/s/sess-1';
    const view = mount(<App baseUrl="" />);
    await waitFor(() => (view.container.textContent ?? '').includes('hello'));
    interact(() => {
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'n', altKey: true, bubbles: true, cancelable: true }));
    });
    await waitFor(() => window.location.hash === '#/');
    await waitFor(() => view.container.querySelector('[data-testid="settings-page"]') === null && (view.container.textContent ?? '').includes('能力包'));
    view.unmount();
  });
});