// 定时任务面板：空列表不是错误；nextMs 为 null 是「不再触发」而不是「未知」。
import { describe, expect, it } from 'vitest';
import { MorrowSchedules } from './MorrowSchedules';
import { demoModel } from '../shared/demo';
import { mount } from '../../test/render';

describe('MorrowSchedules', () => {
  it('lists one row per task with its rule and next occurrence', () => {
    const model = demoModel('demo-morrow');
    const view = mount(<MorrowSchedules schedules={model.schedules} onClose={() => undefined} />);
    expect(view.container.querySelectorAll('.mo-sched').length).toBe(model.schedules.length);
    expect(view.container.textContent ?? '').toContain('FREQ=WEEKLY');
    expect(view.container.textContent ?? '').toContain('已跑 6 次');
    view.unmount();
  });

  it('says a rule that never fires again instead of drawing a blank', () => {
    const model = demoModel('demo-morrow');
    const view = mount(<MorrowSchedules schedules={model.schedules} onClose={() => undefined} />);
    expect(view.container.textContent ?? '').toContain('不再触发');
    view.unmount();
  });

  it('draws an empty state rather than an empty list', () => {
    const view = mount(<MorrowSchedules schedules={[]} onClose={() => undefined} />);
    expect(view.container.querySelector('.mo-canvas-empty')).not.toBeNull();
    expect(view.container.querySelector('.mo-sched-list')).toBeNull();
    view.unmount();
  });

  it('registry diagnostics are one note above the list, not copied onto rows', () => {
    const view = mount(
      <MorrowSchedules
        schedules={[]}
        diagnostics={['registry: line 3 has no prompt', 'registry: task a1c is paused']}
        onClose={() => undefined}
      />,
    );
    expect(view.container.querySelector('.mo-sched-registry-note')).not.toBeNull();
    expect(view.container.textContent ?? '').toContain('line 3 has no prompt');
    expect(view.container.querySelectorAll('.mo-sched').length).toBe(0);
    view.unmount();
  });
});
