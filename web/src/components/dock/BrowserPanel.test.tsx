import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { interact, mount, typeInto, flush } from '../../test/render';
import { BrowserPanel } from './BrowserPanel';
import { readBrowserUrl } from '../../state/workspace/browser';

let live: ReturnType<typeof mount> | null = null;

beforeEach(() => {
  window.localStorage.clear();
});

afterEach(() => {
  live?.unmount();
  live = null;
  vi.restoreAllMocks();
});

function submitAddress(container: HTMLElement, value: string): void {
  const input = container.querySelector('[data-testid="browser-address"]') as HTMLInputElement;
  typeInto(input, value);
  const form = input.closest('form') as HTMLFormElement;
  interact(() => {
    form.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
  });
}

describe('BrowserPanel', () => {
  it('starts with an empty state and refuses a non-http scheme', () => {
    live = mount(<BrowserPanel sessionId="s1" />);
    const container = live.container;
    expect(container.querySelector('[data-testid="browser-empty"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="browser-frame"]')).toBeNull();

    submitAddress(container, 'javascript:alert(1)');
    expect(container.textContent).toContain('只接受 http:// 或 https:// 地址');
    expect(container.querySelector('[data-testid="browser-frame"]')).toBeNull();
  });

  it('opens a loopback URL, reloads it, and records application history', async () => {
    live = mount(<BrowserPanel sessionId="s1" />);
    const container = live.container;

    submitAddress(container, '127.0.0.1:9700/healthz');
    const frame = container.querySelector('[data-testid="browser-frame"]') as HTMLIFrameElement;
    expect(frame.getAttribute('src')).toBe('http://127.0.0.1:9700/healthz');
    expect(container.querySelector('[data-testid="browser-back"]')?.hasAttribute('disabled')).toBe(true);
    expect((container.querySelector('[data-testid="browser-forward"]') as HTMLButtonElement).disabled).toBe(
      true,
    );
    await flush();
    expect(readBrowserUrl('s1')).toBe('http://127.0.0.1:9700/healthz');

    interact(() => frame.dispatchEvent(new Event('load')));
    expect(container.textContent).toContain('已载入');

    // Reload remounts the iframe (the only honest way to do it cross-origin)
    // and keeps the address as one history entry.
    interact(() => (container.querySelector('[data-testid="browser-reload"]') as HTMLElement).click());
    expect(container.querySelector('[data-testid="browser-frame"]')).not.toBeNull();
    expect(container.textContent).toContain('正在打开');
  });

  it('backs up through the addresses it submitted and truncates the forward tail', async () => {
    live = mount(<BrowserPanel sessionId="s1" />);
    const container = live.container;

    submitAddress(container, 'https://a.example/');
    await flush();
    submitAddress(container, 'https://b.example/');
    await flush();

    const back = container.querySelector('[data-testid="browser-back"]') as HTMLButtonElement;
    expect(back.disabled).toBe(false);
    interact(() => back.click());
    const frame = container.querySelector('[data-testid="browser-frame"]') as HTMLIFrameElement;
    expect(frame.getAttribute('src')).toBe('https://a.example/');
    expect((container.querySelector('[data-testid="browser-address"]') as HTMLInputElement).value).toBe(
      'https://a.example/',
    );
    expect((container.querySelector('[data-testid="browser-forward"]') as HTMLButtonElement).disabled).toBe(
      false,
    );

    submitAddress(container, 'https://c.example/');
    await flush();
    expect((container.querySelector('[data-testid="browser-forward"]') as HTMLButtonElement).disabled).toBe(
      true,
    );
    expect(readBrowserUrl('s1')).toBe('https://c.example/');
  });

  it('opens externally and can temporarily remove the iframe sandbox', () => {
    live = mount(<BrowserPanel sessionId="s1" />);
    const container = live.container;
    const open = vi.spyOn(window, 'open').mockImplementation(() => null);

    submitAddress(container, 'https://example.com/');
    const frame = container.querySelector('[data-testid="browser-frame"]') as HTMLIFrameElement;
    expect(frame.getAttribute('sandbox')).toContain('allow-scripts');
    expect(frame.getAttribute('sandbox')).toContain('allow-popups-to-escape-sandbox');

    interact(() => (container.querySelector('[data-testid="browser-external"]') as HTMLElement).click());
    expect(open).toHaveBeenCalledWith('https://example.com/', '_blank', 'noopener,noreferrer');

    interact(() => (container.querySelector('[data-testid="browser-sandbox"]') as HTMLElement).click());
    expect(frame.hasAttribute('sandbox')).toBe(false);
    expect(container.textContent).toContain('沙箱已临时关闭');
    expect((container.querySelector('[data-testid="browser-sandbox"]') as HTMLElement).getAttribute('aria-pressed')).toBe(
      'false',
    );
  });

  it('explains a frame that never loads and keeps the system-browser escape hatch', () => {
    vi.useFakeTimers();
    try {
      live = mount(<BrowserPanel sessionId="s1" />);
      const container = live.container;
      submitAddress(container, 'https://blocked.example/');
      expect(container.querySelector('[data-testid="browser-blocked"]')).toBeNull();
      interact(() => {
        vi.advanceTimersByTime(5_000);
      });
      const fallback = container.querySelector('[data-testid="browser-blocked"]');
      expect(fallback?.textContent).toContain('X-Frame-Options');
      const open = vi.spyOn(window, 'open').mockImplementation(() => null);
      interact(() => (fallback?.querySelector('button') as HTMLElement).click());
      expect(open).toHaveBeenCalledWith('https://blocked.example/', '_blank', 'noopener,noreferrer');
    } finally {
      vi.useRealTimers();
    }
  });

  it('restores the last address after a remount', () => {
    live = mount(<BrowserPanel sessionId="s1" />);
    submitAddress(live.container, 'https://example.com/start');
    live.unmount();
    live = mount(<BrowserPanel sessionId="s1" />);
    expect((live.container.querySelector('[data-testid="browser-address"]') as HTMLInputElement).value).toBe(
      'https://example.com/start',
    );
    expect(
      (live.container.querySelector('[data-testid="browser-frame"]') as HTMLIFrameElement).getAttribute('src'),
    ).toBe('https://example.com/start');
  });
});
