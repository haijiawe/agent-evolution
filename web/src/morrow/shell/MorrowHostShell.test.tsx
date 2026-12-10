// 宿主与旧会话页共用同一条失败回合收尾条。这个测试只钉住宿主这一侧的接线：
// 不重新测 SessionStore 的状态机（那在 SessionView.test.tsx 里），只确认
// retryPrompt 会出现在对话列、三个按钮真的把动作交回调用方。
import { describe, expect, it, vi } from 'vitest';
import { MorrowHostShell } from './MorrowHostShell';
import { DEMO_PRIMARY_ID, demoModel } from '../shared/demo';
import { interact, mount } from '../../test/render';

function mountHost(retryPrompt: Parameters<typeof MorrowHostShell>[0]['retryPrompt']) {
  return mount(
    <MorrowHostShell
      model={demoModel(DEMO_PRIMARY_ID)}
      onNewSession={() => {}}
      onOpenSession={() => {}}
      onOpenSettings={() => {}}
      onLeave={() => {}}
      onSend={() => Promise.resolve(true)}
      onStop={() => Promise.resolve(true)}
      retryPrompt={retryPrompt}
      onRenameSession={() => {}}
      onArchiveSession={() => {}}
      onDeleteSession={() => {}}
    />,
  );
}

describe('MorrowHostShell retry prompt', () => {
  it('renders the failed turn and wires continue / retry / abandon', () => {
    const onContinue = vi.fn();
    const onRetry = vi.fn();
    const onAbandon = vi.fn();
    const view = mountHost({
      target: { turn: 2, reason: 'error' },
      busy: null,
      onContinue,
      onRetry,
      onAbandon,
    });

    expect(view.container.querySelector('[data-testid="host-retry-turn"]')).not.toBeNull();
    expect(view.container.textContent).toContain('第 2 轮没有完成');
    const button = (label: string) =>
      Array.from(view.container.querySelectorAll<HTMLButtonElement>('button')).find(
        (node) => node.textContent === label,
      );
    interact(() => button('继续这一轮')?.click());
    interact(() => button('重试上一轮')?.click());
    interact(() => button('放弃这一轮')?.click());
    expect(onContinue).toHaveBeenCalledTimes(1);
    expect(onRetry).toHaveBeenCalledTimes(1);
    expect(onAbandon).toHaveBeenCalledTimes(1);
    view.unmount();
  });

  it('disables the actions while a retry is in flight', () => {
    const view = mountHost({
      target: { turn: 3, reason: 'cancelled' },
      busy: 'retry',
      onContinue: () => {},
      onRetry: () => {},
      onAbandon: () => {},
    });
    const retry = Array.from(view.container.querySelectorAll<HTMLButtonElement>('button')).find(
      (node) => node.textContent === '重试中…',
    );
    expect(retry?.disabled).toBe(true);
    view.unmount();
  });

  it('shows an action failure without pretending it was a turn failure', () => {
    const view = mount(
      <MorrowHostShell
        model={demoModel(DEMO_PRIMARY_ID)}
        onNewSession={() => {}}
        onOpenSession={() => {}}
        onOpenSettings={() => {}}
        onLeave={() => {}}
        onSend={() => Promise.resolve(true)}
        onStop={() => Promise.resolve(true)}
        actionError="retry failed: network down"
        onDismissActionError={() => {}}
        onRenameSession={() => {}}
        onArchiveSession={() => {}}
        onDeleteSession={() => {}}
      />,
    );
    expect(view.container.querySelector('[data-testid="host-action-error"]')).not.toBeNull();
    expect(view.container.textContent).toContain('retry failed: network down');
    expect(view.container.querySelector('[data-testid="host-retry-turn"]')).toBeNull();
    view.unmount();
  });

  it('offers only the General and Coding view presets', () => {
    const view = mountHost(null);
    const labels = Array.from(view.container.querySelectorAll<HTMLButtonElement>('.mo-host-preset'))
      .map((node) => node.textContent);
    expect(labels).toEqual(['通用', '编程']);
    expect(view.container.textContent).not.toContain('交付清单');
    view.unmount();
  });

  it('opens the browser preview from the panel menu', () => {
    window.localStorage.clear();
    const view = mountHost(null);
    const menu = Array.from(view.container.querySelectorAll<HTMLButtonElement>('button')).find(
      (node) => node.textContent?.trim() === '面板' && node.classList.contains('mo-host-desktop-only'),
    );
    interact(() => menu?.click());
    const preview = Array.from(view.container.querySelectorAll<HTMLButtonElement>('button')).find(
      (node) => node.textContent?.includes('浏览器预览'),
    );
    interact(() => preview?.click());
    expect(view.container.querySelector('[data-testid="browser-panel"]')).not.toBeNull();
    expect(view.container.textContent).toContain('127.0.0.1:5173');
    view.unmount();
    window.localStorage.clear();
  });
});
