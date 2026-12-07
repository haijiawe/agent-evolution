// 右栏开关：标题栏那个按钮管的是「右栏在不在」，不是「画布在不在」。
// 这是接上团队/交付两个面板之后暴露出来的问题：它们原来只能靠自己的「收起」
// 回到画布，标题栏的画布开关对它们完全无效。
import { describe, expect, it, vi } from 'vitest';
import { MorrowShell } from './MorrowShell';
import { DEMO_PRIMARY_ID, demoModel } from '../shared/demo';
import { interact, mount } from '../../test/render';

function shell(overrides: Record<string, unknown> = {}) {
  const model = demoModel(DEMO_PRIMARY_ID);
  return {
    model,
    props: {
      model,
      onNewSession: () => undefined,
      onOpenSession: () => undefined,
      onOpenSettings: () => undefined,
      onLeave: () => undefined,
      onToggleCanvas: vi.fn(),
      onSend: () => Promise.resolve(true),
      onStop: () => Promise.resolve(true),
      canvasOpen: true,
      draft: '',
      onDraftChange: () => undefined,
      onRenameSession: () => undefined,
      onArchiveSession: () => undefined,
      onDeleteSession: () => undefined,
      ...overrides,
    },
  };
}

describe('MorrowShell right rail', () => {
  it('switches from a panel back to the canvas instead of hiding the rail', () => {
    const { props } = shell();
    const view = mount(<MorrowShell {...props} />);
    const buttons = Array.from(view.container.querySelectorAll<HTMLButtonElement>('.sb-projects'));
    interact(() => buttons[0]?.click());
    expect(view.container.querySelector('.mo-board')).not.toBeNull();
    // 此时再点标题栏开关：应当回到画布，而不是把右栏整个关掉。
    const toggle = view.container.querySelector<HTMLButtonElement>('.tb-canvas-toggle');
    if (toggle === null) throw new Error('missing toggle');
    interact(() => toggle.click());
    expect(view.container.querySelector('.mo-board')).toBeNull();
    expect(view.container.querySelector('.mo-canvas-track')).not.toBeNull();
    view.unmount();
  });

  it('reports the rail as open even when a non-canvas panel is showing', () => {
    const { props } = shell();
    const view = mount(<MorrowShell {...props} />);
    const buttons = Array.from(view.container.querySelectorAll<HTMLButtonElement>('.sb-projects'));
    interact(() => buttons[1]?.click());
    // 切到交付面板时画布自己的 open 仍是 true，按钮不能因此显示成「已展开画布」；
    // 它问的是右栏在不在，而右栏确实在。
    const toggle = view.container.querySelector('.tb-canvas-toggle');
    expect(toggle?.getAttribute('aria-pressed')).toBe('true');
    expect(view.container.querySelector('.mo-present')).not.toBeNull();
    view.unmount();
  });

  it('hands the toggle to the model when the canvas is already showing', () => {
    const { props } = shell();
    const view = mount(<MorrowShell {...props} />);
    const toggle = view.container.querySelector<HTMLButtonElement>('.tb-canvas-toggle');
    if (toggle === null) throw new Error('missing toggle');
    interact(() => toggle.click());
    expect(props.onToggleCanvas).toHaveBeenCalledTimes(1);
    view.unmount();
  });
});
