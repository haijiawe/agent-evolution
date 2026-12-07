// 目标面板：五条判据，都是 crates/server/src/goal_route.rs 的 `read`/`report` 契约在
// 界面上的投影。
//
//   * `{"goal": null}` 是一句陈述，不是错误块，也不是空列表；
//   * 有目标时给出**轮数与状态**，而轮数是 rounds + 1（goal/created 已经花掉第 1 轮）；
//   * 读失败照抄后端原文，并且绝不画成「没有目标」；
//   * 加载中与「从没设过目标」说的不是同一句话；
//   * nextRound 缺席（预算花完但日志里还没有 goal/ended）说成「没有下一轮」，不写 rounds + 1。
import { describe, expect, it, vi } from 'vitest';
import { MorrowGoal, goalBudgetText, goalRoundText, type GoalApi } from './MorrowGoal';
import { demoModel } from '../shared/demo';
import type { MorrowShellModel } from '../shared/types';
import type { Goal } from '../../api/delivery/goal';
import { interact, mount, waitFor } from '../../test/render';

const SESSION = 'demo-morrow';

/** 与 parseGoal 产出同形；nextRound 缺席就是「没有下一轮」。 */
function goal(overrides: Partial<Goal> = {}): Goal {
  // nextRound 是服务端在该轮真会跑时才给的成员：rounds 2 = 第 3 轮，下一轮是第 4 轮。
  return {
    id: 'g1',
    text: '把登录页的报错改成中文',
    maxRounds: 5,
    rounds: 2,
    status: 'active',
    nextRound: 4,
    ...overrides,
  };
}

/** 一个马上有答案的数据源。 */
function source(next: Goal | null): GoalApi {
  return { getGoal: vi.fn(async () => next) };
}

/** 一个永远不回答的数据源：加载中那一态只能这样观察。 */
function pending(): GoalApi {
  return { getGoal: vi.fn(() => new Promise<Goal | null>(() => undefined)) };
}

function model(overrides: Partial<MorrowShellModel> = {}): MorrowShellModel {
  return { ...demoModel(SESSION), ...overrides };
}

describe('MorrowGoal', () => {
  it('reads {"goal": null} as a statement, not as an error block', async () => {
    const api = source(null);
    const view = mount(<MorrowGoal model={model()} source={api} onClose={() => undefined} />);
    await waitFor(() => view.container.querySelector('.mo-goal-none') !== null);

    expect(api.getGoal).toHaveBeenCalledWith(SESSION);
    const text = view.container.textContent ?? '';
    expect(text).toContain('这个会话从没设过目标');
    // 陈述与故障必须是两个画面：null 被画进错误块，读者会去找一个不存在的 bug。
    expect(view.container.querySelector('.mo-goal-error')).toBeNull();
    expect(text).not.toContain('读不到');
    view.unmount();
  });

  it('shows the round and the status when the session does have a goal', async () => {
    const view = mount(
      <MorrowGoal model={model()} source={source(goal())} onClose={() => undefined} />,
    );
    await waitFor(() => view.container.querySelector('.mo-goal-status') !== null);

    // rounds 数的是续接次数：续接两次 = 第 3 轮。直接写 rounds 会让每个目标早一轮。
    expect(view.container.querySelector('.mo-goal-round')?.textContent).toBe('第 3/5 轮');
    const chip = view.container.querySelector('.mo-goal-status');
    expect(chip?.textContent).toBe('进行中');
    // 状态既是词也是 class：颜色不是唯一信号。
    expect(chip?.className).toContain('is-active');
    const text = view.container.textContent ?? '';
    expect(text).toContain('把登录页的报错改成中文');
    expect(text).toContain('第 4 轮会接着跑');
    expect(text).toContain('预算 5 轮 · 已用 3 轮 · 还剩 2 轮');
    expect(view.container.querySelectorAll('.mo-goal-seg')).toHaveLength(5);
    view.unmount();
  });

  it('copies the backend原文 when the read fails, and never calls it "no goal"', async () => {
    const api: GoalApi = {
      getGoal: vi.fn(async () => {
        throw new Error('log_read_failed: 会话日志读坏了');
      }),
    };
    const view = mount(<MorrowGoal model={model()} source={api} onClose={() => undefined} />);
    await waitFor(() => view.container.querySelector('.mo-goal-error') !== null);

    const text = view.container.textContent ?? '';
    expect(text).toContain('读不到这个会话的目标');
    expect(text).toContain('log_read_failed: 会话日志读坏了');
    // 读失败不许画成空态：那会把「没读到」读成「没有目标」。
    expect(view.container.querySelector('.mo-goal-none')).toBeNull();
    expect(text).not.toContain('从没设过目标');
    view.unmount();
  });

  it('says something different while loading than when there is no goal', async () => {
    const loading = mount(
      <MorrowGoal model={model()} source={pending()} onClose={() => undefined} />,
    );
    const loadingText = loading.container.textContent ?? '';
    expect(loading.container.querySelector('.mo-goal-loading')?.textContent).toContain('正在读取目标');
    expect(loading.container.querySelector('.mo-goal-none')).toBeNull();
    expect(loadingText).not.toContain('从没设过目标');
    loading.unmount();

    const none = mount(<MorrowGoal model={model()} source={source(null)} onClose={() => undefined} />);
    await waitFor(() => none.container.querySelector('.mo-goal-none') !== null);
    // 两个画面的字面必须不同：同一条提示会让「还没读」永远读成「没有」。
    expect(none.container.querySelector('.mo-goal-loading')).toBeNull();
    expect(none.container.textContent ?? '').not.toBe(loadingText);
    none.unmount();
  });

  it('reports a spent budget as "no next round" instead of promising rounds + 1', async () => {
    // 服务端对 active 但预算花完的目标不给 nextRound（goal_route.rs 的 view()）。
    const view = mount(
      <MorrowGoal
        model={model()}
        // 预算 5 轮、已续接 4 次 = 第 5 轮跑到轮，服务端不给 nextRound（成员缺席）。
        source={source({ id: 'g1', text: '把登录页的报错改成中文', maxRounds: 5, rounds: 4, status: 'active' })}
        onClose={() => undefined}
      />,
    );
    await waitFor(() => view.container.querySelector('.mo-goal-status') !== null);
    const text = view.container.textContent ?? '';
    expect(text).toContain('轮次预算已经花完');
    expect(text).not.toContain('第 5 轮会接着跑');
    // 「没有下一轮」压暗但仍在：它是这个目标最重要的一句事实之一。
    expect(view.container.querySelector('.mo-goal-row.is-muted')).not.toBeNull();
    view.unmount();
  });

  it('marks a blocked goal as stopped, not as finished', async () => {
    const view = mount(
      <MorrowGoal model={model()} source={source(goal({ status: 'blocked' }))} onClose={() => undefined} />,
    );
    await waitFor(() => view.container.querySelector('.mo-goal-status') !== null);
    const text = view.container.textContent ?? '';
    expect(text).toContain('已阻塞');
    expect(text).toContain('它不是完成');
    expect(text).not.toContain('已完成');
    view.unmount();
  });

  it('has nothing to read without an active session, and asks nobody', () => {
    const api = source(goal());
    const view = mount(
      <MorrowGoal model={model({ activeSessionId: null })} source={api} onClose={() => undefined} />,
    );
    // 没有会话就没有日志可读：这不是「没有目标」，所以一个请求也不发。
    expect((api.getGoal as ReturnType<typeof vi.fn>).mock.calls.length).toBe(0);
    expect(view.container.textContent ?? '').toContain('没有选中的会话');
    view.unmount();
  });

  it('keeps the panel root in the shape every non-canvas panel uses', () => {
    let closed = 0;
    const view = mount(
      <MorrowGoal
        model={model()}
        source={source(null)}
        onClose={() => {
          closed += 1;
        }}
      />,
    );
    expect(view.container.querySelector('section.mo-canvas-track')?.getAttribute('aria-label')).toBe('目标');
    interact(() => (view.container.querySelector('.mo-canvas-close') as HTMLButtonElement).click());
    expect(closed).toBe(1);
    view.unmount();
  });
});

// 纯函数本身也钉一下：它们被面板和测试共用，改钳制会同时改两个画面。
describe('goal domain helpers', () => {
  it('clamps the round into the budget it is drawn against', () => {
    expect(goalRoundText(1, 5)).toBe('第 1/5 轮');
    expect(goalRoundText(0, 5)).toBe('第 1/5 轮');
    expect(goalRoundText(9, 5)).toBe('第 5/5 轮');
    // 预算读不出来时是 0（api/delivery/goal.ts 的 count 兜底）：显示「第 1/1 轮」而不是「第 1/0 轮」。
    expect(goalRoundText(1, 0)).toBe('第 1/1 轮');
  });

  it('counts turns from rounds + 1, and never spends more than the budget', () => {
    expect(goalBudgetText({ rounds: 0, maxRounds: 5 })).toBe('预算 5 轮 · 已用 1 轮 · 还剩 4 轮');
    expect(goalBudgetText({ rounds: 2, maxRounds: 5 })).toBe('预算 5 轮 · 已用 3 轮 · 还剩 2 轮');
    expect(goalBudgetText({ rounds: 9, maxRounds: 5 })).toBe('预算 5 轮 · 已用 5 轮 · 还剩 0 轮');
  });
});