import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { AppFrame } from './AppFrame';
import { interact, mount } from '../../test/render';

function setViewport(width: number): void {
  Object.defineProperty(window, 'innerWidth', {
    configurable: true,
    writable: true,
    value: width,
  });
}

function stubMatchMedia(): void {
  window.matchMedia = ((query: string) => ({
    matches: false,
    media: query,
    onchange: null,
    addEventListener: () => {},
    removeEventListener: () => {},
    addListener: () => {},
    removeListener: () => {},
    dispatchEvent: () => false,
  })) as unknown as typeof window.matchMedia;
}

beforeEach(() => {
  stubMatchMedia();
  setViewport(1440);
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe('AppFrame', () => {
  it('renders the three columns', () => {
    const view = mount(
      <AppFrame sidebar={<nav>侧栏</nav>} right={<aside>右栏</aside>}>
        <main>中列</main>
      </AppFrame>,
    );
    expect(view.container.querySelector('[data-testid="frame-sidebar"]')?.textContent).toContain('侧栏');
    expect(view.container.querySelector('[data-testid="frame-centre"]')?.textContent).toContain('中列');
    expect(view.container.querySelector('[data-testid="frame-right"]')?.textContent).toContain('右栏');
    view.unmount();
  });

  it('has no right column when right is null', () => {
    const view = mount(
      <AppFrame sidebar={<nav />} right={null}>
        <main>中列</main>
      </AppFrame>,
    );
    expect(view.container.querySelector('[data-testid="frame-right"]')).toBeNull();
    expect(view.container.querySelector('[data-testid="frame-grip-right"]')).toBeNull();
    view.unmount();
  });

  it('gives the sidebar the 56px rail width when collapsed', () => {
    const view = mount(
      <AppFrame sidebar={<nav />} collapsed>
        <main />
      </AppFrame>,
    );
    const sidebar = view.container.querySelector('[data-testid="frame-sidebar"]') as HTMLElement;
    const style = sidebar.getAttribute('style') ?? '';
    // The collapsed rail is a fixed 56px track expressed on the grid template.
    const frame = sidebar.parentElement as HTMLElement;
    expect(frame.style.gridTemplateColumns.startsWith('56px')).toBe(true);
    void style;
    view.unmount();
  });

  it('turns the sidebar into a drawer below 700px', () => {
    setViewport(700);
    const view = mount(
      <AppFrame sidebar={<nav>侧栏</nav>} right={<aside />}>
        <main />
      </AppFrame>,
    );
    const sidebar = view.container.querySelector('[data-testid="frame-sidebar"]') as HTMLElement;
    expect(sidebar.className).toContain('frame-sidebar-drawer');
    // Drawer mode is a single column: the sidebar leaves the grid.
    expect(view.container.querySelector('.frame-drawer')).not.toBeNull();
    view.unmount();
  });

  it('fires onCollapsedChange when Mod+B is pressed', () => {
    const onCollapsedChange = vi.fn();
    const view = mount(
      <AppFrame sidebar={<nav />} collapsed={false} onCollapsedChange={onCollapsedChange}>
        <main />
      </AppFrame>,
    );
    interact(() => {
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'b', metaKey: true }));
    });
    expect(onCollapsedChange).toHaveBeenCalledWith(true);
    view.unmount();
  });

  it('steps the right width by 24px on arrow keys', () => {
    const onRightWidthChange = vi.fn();
    setViewport(1440);
    const view = mount(
      <AppFrame
        sidebar={<nav />}
        right={<aside />}
        rightWidth={400}
        onRightWidthChange={onRightWidthChange}
      >
        <main />
      </AppFrame>,
    );
    const grip = view.container.querySelector('[data-testid="frame-grip-right"]') as HTMLElement;
    expect(grip.getAttribute('role')).toBe('separator');
    interact(() => {
      grip.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
    });
    expect(onRightWidthChange).toHaveBeenLastCalledWith(400 - 24);
    interact(() => {
      grip.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowLeft', bubbles: true }));
    });
    expect(onRightWidthChange).toHaveBeenLastCalledWith(400 + 24);
    view.unmount();
  });

  // The grip is absolutely positioned inside .frame and measured from its right
  // edge, so it has to sit rightTrack px in, straddling the border by 3px. It
  // used to be placed at viewport - rightTrack, i.e. 229px inside the chat
  // column on a 1440 window.
  it('puts the grip on the border between the centre and the right column', () => {
    const view = mount(
      <AppFrame sidebar={<nav />} right={<aside />} rightWidth={605}>
        <main />
      </AppFrame>,
    );
    const frame = view.container.querySelector('[data-testid="frame-centre"]')?.parentElement as HTMLElement;
    expect(frame.style.gridTemplateColumns).toBe('248px minmax(400px, 1fr) minmax(0px, 605px)');
    const grip = view.container.querySelector('[data-testid="frame-grip-right"]') as HTMLElement;
    expect(grip.style.right).toBe('602px');
    view.unmount();
  });

  // A closed drawer used to keep painting over the centre at z-index 71 with no
  // mask and no visible control: below 768px the app was unusable with a mouse.
  it('a closed drawer hides itself and leaves a visible way back in', () => {
    setViewport(700);
    const onCollapsedChange = vi.fn();
    const view = mount(
      <AppFrame sidebar={<nav>侧栏</nav>} collapsed onCollapsedChange={onCollapsedChange}>
        <main>中列</main>
      </AppFrame>,
    );
    const frame = view.container.querySelector('.frame') as HTMLElement;
    // The class pair is what frame.css uses to slide the drawer out of sight and
    // out of the tab order while keeping it mounted.
    expect(frame.className).toContain('frame-drawer');
    expect(frame.className).toContain('frame-collapsed');
    expect(view.container.querySelector('[data-testid="frame-drawer-mask"]')).toBeNull();
    const open = view.container.querySelector<HTMLButtonElement>('[data-testid="frame-drawer-open"]');
    expect(open).not.toBeNull();
    expect(open?.getAttribute('aria-label')).toBe('打开侧边栏');
    expect(open?.getAttribute('title')).toContain('Ctrl+B');
    interact(() => open?.click());
    expect(onCollapsedChange).toHaveBeenCalledWith(false);
    view.unmount();
  });

  it('an open drawer has no open button and its mask closes it', () => {
    setViewport(700);
    const onCollapsedChange = vi.fn();
    const view = mount(
      <AppFrame sidebar={<nav>侧栏</nav>} collapsed={false} onCollapsedChange={onCollapsedChange}>
        <main>中列</main>
      </AppFrame>,
    );
    expect(view.container.querySelector('[data-testid="frame-drawer-open"]')).toBeNull();
    const mask = view.container.querySelector<HTMLElement>('[data-testid="frame-drawer-mask"]');
    expect(mask).not.toBeNull();
    interact(() => mask?.click());
    expect(onCollapsedChange).toHaveBeenCalledWith(true);
    view.unmount();
  });

  it('a wide frame draws no drawer button', () => {
    const view = mount(
      <AppFrame sidebar={<nav />} collapsed>
        <main />
      </AppFrame>,
    );
    expect(view.container.querySelector('[data-testid="frame-drawer-open"]')).toBeNull();
    view.unmount();
  });

  // 全屏是操作者明确要的例外：computeColumns 平时把右栏封顶在 0.7 视口，
  // 全屏时右栏拿走侧栏以外的全部宽度，中列收成 0 宽但**保持挂载**——
  // 卸载会丢掉转录滚动位置和 composer 里没发出去的草稿。
  it('fullscreen gives the dock everything beside the sidebar and keeps the centre mounted', () => {
    const view = mount(
      <AppFrame sidebar={<nav>侧栏</nav>} right={<aside>右栏</aside>} rightFullscreen>
        <main>中列</main>
      </AppFrame>,
    );
    const frame = view.container.querySelector('[data-testid="frame-centre"]')?.parentElement as HTMLElement;
    expect(frame.style.gridTemplateColumns).toBe('248px 0px minmax(0px, 1192px)');
    expect(view.container.querySelector('[data-testid="frame-centre"]')?.textContent).toContain('中列');
    const right = view.container.querySelector('[data-testid="frame-right"]') as HTMLElement;
    expect(right.getAttribute('data-fullscreen')).toBe('true');
    // 全屏时没有可拖的边界，手柄不该出现。
    expect(view.container.querySelector('[data-testid="frame-grip-right"]')).toBeNull();
    view.unmount();
  });

  it('fullscreen measures from the rail when the sidebar is collapsed', () => {
    const view = mount(
      <AppFrame sidebar={<nav />} right={<aside />} collapsed rightFullscreen>
        <main />
      </AppFrame>,
    );
    const frame = view.container.querySelector('[data-testid="frame-centre"]')?.parentElement as HTMLElement;
    expect(frame.style.gridTemplateColumns).toBe('56px 0px minmax(0px, 1384px)');
    view.unmount();
  });

  it('the drawer ignores fullscreen: the sidebar is out of flow there', () => {
    setViewport(700);
    const view = mount(
      <AppFrame sidebar={<nav />} right={<aside />} rightFullscreen>
        <main>中列</main>
      </AppFrame>,
    );
    const frame = view.container.querySelector('[data-testid="frame-centre"]')?.parentElement as HTMLElement;
    // CSSOM 会把无单位的 0 归一成 0px，这里按浏览器读回来的样子断言。
    expect(frame.style.gridTemplateColumns).toBe('minmax(0px, 1fr)');
    const right = view.container.querySelector('[data-testid="frame-right"]') as HTMLElement;
    expect(right.hasAttribute('data-fullscreen')).toBe(false);
    expect(view.container.querySelector('[data-testid="frame-centre"]')?.textContent).toContain('中列');
    view.unmount();
  });

  // 1024 is the wide-layout line; 800 still has the sidebar rail but cannot
  // afford a third 300px column. The dock must remain reachable there, so it
  // slides over the centre instead of disappearing with the track.
  it('a right slide-over owns no track and closes through its mask', () => {
    setViewport(800);
    const onClose = vi.fn();
    const view = mount(
      <AppFrame
        sidebar={<nav />}
        collapsed
        right={<aside>右栏</aside>}
        rightOverlay
        rightOverlayOpen
        onRightOverlayClose={onClose}
      >
        <main>中列</main>
      </AppFrame>,
    );
    const right = view.container.querySelector('[data-testid="frame-right"]') as HTMLElement;
    expect(right.className).toContain('frame-right-overlay');
    expect(right.getAttribute('data-right-open')).toBe('true');
    expect(right.getAttribute('role')).toBe('dialog');
    expect(right.getAttribute('aria-modal')).toBe('true');
    // The centre is not narrowed by a track that the overlay does not own.
    const frame = view.container.querySelector('[data-testid="frame-centre"]')?.parentElement as HTMLElement;
    expect(frame.style.gridTemplateColumns).toContain('minmax(0px, 0px)');
    expect(view.container.querySelector('[data-testid="frame-grip-right"]')).toBeNull();
    const mask = view.container.querySelector<HTMLElement>('[data-testid="frame-right-mask"]');
    expect(mask).not.toBeNull();
    interact(() => mask?.click());
    expect(onClose).toHaveBeenCalledTimes(1);
    // Escape is the keyboard equivalent of the mask; it does not leak to the
    // conversation behind the dialog.
    interact(() => {
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
    });
    expect(onClose).toHaveBeenCalledTimes(2);
    view.unmount();
  });

  it('a closed slide-over is out of sight and has no mask', () => {
    setViewport(700);
    const view = mount(
      <AppFrame sidebar={<nav />} right={<aside />} rightOverlay rightOverlayOpen={false}>
        <main />
      </AppFrame>,
    );
    const right = view.container.querySelector('[data-testid="frame-right"]') as HTMLElement;
    expect(right.getAttribute('data-right-open')).toBe('false');
    expect(right.hasAttribute('aria-modal')).toBe(false);
    expect(view.container.querySelector('[data-testid="frame-right-mask"]')).toBeNull();
    view.unmount();
  });
});
