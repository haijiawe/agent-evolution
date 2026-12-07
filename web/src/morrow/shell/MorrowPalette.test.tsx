// 命令面板：只列真的能做的（两条 slash 命令 + 会话切换），
// 键盘上下与 Enter 都真的执行，而不是只移动高亮。
import { describe, expect, it, vi } from 'vitest';
import { MorrowPalette } from './MorrowPalette';
import { demoModel } from '../shared/demo';
import { interact, mount } from '../../test/render';

function open(overrides: Record<string, unknown> = {}) {
  const model = demoModel('demo-morrow');
  return {
    model,
    props: {
      open: true,
      sessions: model.sessions,
      activeSessionId: model.activeSessionId,
      onClose: () => undefined,
      onOpenSession: () => undefined,
      onInsertCommand: () => undefined,
      ...overrides,
    },
  };
}

describe('MorrowPalette', () => {
  it('draws nothing when it is closed', () => {
    const { props } = open({ open: false });
    const view = mount(<MorrowPalette {...props} />);
    expect(view.container.querySelector('.mo-palette')).toBeNull();
    view.unmount();
  });

  it('lists both commands and every session', () => {
    const { model, props } = open();
    const view = mount(<MorrowPalette {...props} />);
    const labels = Array.from(view.container.querySelectorAll('.mo-palette-label')).map((n) => n.textContent);
    expect(labels).toContain('/plan');
    expect(labels).toContain('/help');
    expect(labels.length).toBe(2 + model.sessions.length);
    // 分组表头各出现一次。
    const groups = Array.from(view.container.querySelectorAll('.mo-palette-group')).map((n) => n.textContent);
    expect(groups).toEqual(['命令', '会话']);
    view.unmount();
  });

  it('filters by what was typed', () => {
    const { props } = open();
    const view = mount(<MorrowPalette {...props} />);
    const input = view.container.querySelector<HTMLInputElement>('.mo-palette-input');
    if (input === null) throw new Error('missing input');
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
    interact(() => {
      setter?.call(input, 'composer');
      input.dispatchEvent(new Event('input', { bubbles: true }));
    });
    const labels = Array.from(view.container.querySelectorAll('.mo-palette-label')).map((n) => n.textContent ?? '');
    expect(labels.length).toBeGreaterThan(0);
    expect(labels.every((label) => label.toLowerCase().includes('composer'))).toBe(true);
    view.unmount();
  });

  it('runs the highlighted row on Enter and closes', () => {
    const onClose = vi.fn();
    const onInsertCommand = vi.fn();
    const { props } = open({ onClose, onInsertCommand });
    const view = mount(<MorrowPalette {...props} />);
    const input = view.container.querySelector<HTMLInputElement>('.mo-palette-input');
    if (input === null) throw new Error('missing input');
    interact(() => {
      input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    });
    expect(onInsertCommand).toHaveBeenCalledWith('/plan');
    expect(onClose).toHaveBeenCalledTimes(1);
    view.unmount();
  });

  it('moves the highlight with ArrowDown before Enter', () => {
    const onOpenSession = vi.fn();
    const { model, props } = open({ onOpenSession });
    const view = mount(<MorrowPalette {...props} />);
    const input = view.container.querySelector<HTMLInputElement>('.mo-palette-input');
    if (input === null) throw new Error('missing input');
    // 两条命令之后第一行是会话。
    interact(() => {
      for (let i = 0; i < 2; i += 1) {
        input.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }));
      }
    });
    interact(() => {
      input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    });
    expect(onOpenSession).toHaveBeenCalledWith(model.sessions[0]?.id);
    view.unmount();
  });

  it('closes on Escape without running anything', () => {
    const onClose = vi.fn();
    const onInsertCommand = vi.fn();
    const { props } = open({ onClose, onInsertCommand });
    const view = mount(<MorrowPalette {...props} />);
    const input = view.container.querySelector<HTMLInputElement>('.mo-palette-input');
    if (input === null) throw new Error('missing input');
    interact(() => {
      input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    });
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(onInsertCommand).not.toHaveBeenCalled();
    view.unmount();
  });
});
