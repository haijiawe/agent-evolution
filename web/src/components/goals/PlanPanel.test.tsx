import { afterEach, describe, expect, it } from 'vitest';
import { mount, type Mounted } from '../../test/render';
import { PlanPanel } from './PlanPanel';

let live: Mounted | null = null;

afterEach(() => {
  live?.unmount();
  live = null;
});

describe('PlanPanel', () => {
  it('says there is no plan without inventing one', () => {
    live = mount(<PlanPanel plan={null} />);
    const panel = live.container.querySelector('[data-testid="plan-panel"]') as HTMLElement;
    expect(panel.textContent).toContain('还没有计划');
    expect(panel.querySelector('[role="progressbar"]')).toBeNull();
  });

  it('renders steps, the current step and an honest completed count', () => {
    live = mount(
      <PlanPanel
        plan={{
          seq: 9,
          items: [
            { text: '读入口与构建脚本', status: 'completed' },
            { text: '接计划面板', status: 'in_progress' },
            { text: '跑回归', status: 'pending' },
          ],
        }}
      />,
    );
    const panel = live.container.querySelector('[data-testid="plan-panel"]') as HTMLElement;
    expect(panel.textContent).toContain('1 / 3');
    expect(panel.textContent).toContain('正在做第 2 步');
    expect(panel.querySelectorAll('.plan-item')).toHaveLength(3);

    const current = panel.querySelector('[aria-current="step"]') as HTMLElement;
    expect(current.textContent).toContain('接计划面板');
    expect(current.className).toContain('plan-item-in-progress');

    const progress = panel.querySelector('[role="progressbar"]') as HTMLElement;
    expect(progress.getAttribute('aria-valuenow')).toBe('1');
    expect(progress.getAttribute('aria-valuemax')).toBe('3');
  });

  it('does not call all steps done until they are done', () => {
    live = mount(
      <PlanPanel
        plan={{
          seq: 1,
          items: [{ text: '还没开始', status: 'pending' }],
        }}
      />,
    );
    const panel = live.container.querySelector('[data-testid="plan-panel"]') as HTMLElement;
    expect(panel.textContent).toContain('还有 1 步待办');
    expect(panel.textContent).not.toContain('所有步骤都已完成');
  });
});
