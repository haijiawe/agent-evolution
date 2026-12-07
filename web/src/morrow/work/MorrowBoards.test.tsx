// 团队工作板：三态 worker 不许压成布尔，空板不是错误。
import { describe, expect, it } from 'vitest';
import { MorrowBoards } from './MorrowBoards';
import { demoModel } from '../shared/demo';
import { interact, mount } from '../../test/render';

describe('MorrowBoards', () => {
  it('renders a task row per task, with its status word', () => {
    const model = demoModel('demo-morrow');
    const view = mount(<MorrowBoards boards={model.boards} onClose={() => undefined} />);
    const rows = view.container.querySelectorAll('.mo-board-task');
    expect(rows.length).toBe(model.boards[0]?.tasks.length);
    expect(view.container.textContent ?? '').toContain('已完成');
    expect(view.container.textContent ?? '').toContain('待办');
    view.unmount();
  });

  it('keeps a worker with no end line as unknown, not failed', () => {
    const model = demoModel('demo-morrow');
    const view = mount(<MorrowBoards boards={model.boards} onClose={() => undefined} />);
    const unknown = view.container.querySelector('.mo-board-worker.is-unknown');
    expect(unknown).not.toBeNull();
    expect(unknown?.textContent).toContain('未知');
    view.unmount();
  });

  it('says so instead of drawing an empty board', () => {
    const view = mount(<MorrowBoards boards={[]} onClose={() => undefined} />);
    expect(view.container.querySelector('.mo-canvas-empty')).not.toBeNull();
    expect(view.container.querySelector('.mo-board')).toBeNull();
    view.unmount();
  });

  it('closes through the callback it was given', () => {
    let closed = 0;
    const view = mount(<MorrowBoards boards={[]} onClose={() => { closed += 1; }} />);
    const button = view.container.querySelector<HTMLButtonElement>('.mo-canvas-close');
    if (button === null) throw new Error('missing close');
    interact(() => button.click());
    expect(closed).toBe(1);
    view.unmount();
  });
});
