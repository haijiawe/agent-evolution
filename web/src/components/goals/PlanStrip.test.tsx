import { afterEach, describe, expect, it, vi } from 'vitest';
import { interact, mount, type Mounted } from '../../test/render';
import { PlanStrip } from './PlanPanel';

let live: Mounted | null = null;

afterEach(() => {
  live?.unmount();
  live = null;
});

describe('PlanStrip', () => {
  it('summarizes the active step and opens the full page from a real button', () => {
    const onOpen = vi.fn();
    live = mount(
      <PlanStrip
        plan={{
          seq: 9,
          items: [
            { text: '读入口与构建脚本', status: 'completed' },
            { text: '接计划面板', status: 'in_progress' },
            { text: '跑回归', status: 'pending' },
          ],
        }}
        onOpen={onOpen}
      />,
    );
    const strip = live.container.querySelector('[data-testid="plan-strip"]') as HTMLButtonElement;

    expect(strip.textContent).toContain('1 / 3');
    expect(strip.textContent).toContain('接计划面板');
    expect(strip.textContent).toContain('第 2 步 · 进行中');
    expect(strip.textContent).toContain('还有 1 步待办');
    expect(strip.getAttribute('aria-label')).toContain('已完成 1 步，共 3 步');

    interact(() => strip.click());
    expect(onOpen).toHaveBeenCalledTimes(1);
  });

  it('says every step is done only when the count agrees', () => {
    live = mount(
      <PlanStrip
        plan={{
          seq: 2,
          items: [
            { text: '第一步', status: 'completed' },
            { text: '第二步', status: 'completed' },
          ],
        }}
        onOpen={() => undefined}
      />,
    );
    const strip = live.container.querySelector('[data-testid="plan-strip"]') as HTMLElement;

    expect(strip.textContent).toContain('2 / 2');
    expect(strip.textContent).toContain('所有步骤都已完成');
    expect(strip.textContent).not.toContain('待办');
  });

  it('keeps a long plan compact instead of letting the dots flood the strip', () => {
    live = mount(
      <PlanStrip
        plan={{
          seq: 4,
          items: [
            { text: '1', status: 'completed' },
            { text: '2', status: 'completed' },
            { text: '3', status: 'completed' },
            { text: '4', status: 'completed' },
            { text: '5', status: 'completed' },
            { text: '6', status: 'completed' },
            { text: '7', status: 'pending' },
            { text: '8', status: 'pending' },
          ],
        }}
        onOpen={() => undefined}
      />,
    );
    const strip = live.container.querySelector('[data-testid="plan-strip"]') as HTMLElement;

    expect(strip.querySelectorAll('.plan-strip-dot')).toHaveLength(6);
    expect(strip.textContent).toContain('+2');
    expect(strip.textContent).toContain('第 7 步 · 待办');
  });
});
