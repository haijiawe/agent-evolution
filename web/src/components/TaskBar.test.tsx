// The task bar has one job: put the facts a person needs before the transcript.
// These tests pin that order and the two bug-prone cases — no goal (the title
// must not vanish) and a running turn (the current step must name itself).
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Goal } from '../api/goal';
import type { Plan } from '../state/plan';
import { interact, mount } from '../test/render';
import { TaskBar } from './TaskBar';

const goal: Goal = {
  id: 'g1',
  text: '把设置页的保存按钮接到真实接口',
  maxRounds: 6,
  rounds: 1,
  status: 'active',
  nextRound: 3,
};

const plan: Plan = {
  seq: 42,
  items: [
    { text: '读现有设置页的提交路径', status: 'completed' },
    { text: '把保存按钮接到 /api/settings', status: 'in_progress' },
    { text: '补一条保存失败的回归测试', status: 'pending' },
  ],
};

afterEach(() => {
  document.body.innerHTML = '';
});

describe('TaskBar', () => {
  it('prints the goal, the current step, plan progress, and this turn changes', () => {
    const onOpenPlan = vi.fn();
    const onOpenChanges = vi.fn();
    const mounted = mount(
      <TaskBar
        title="设置页改造"
        goal={goal}
        status="running"
        tone="busy"
        plan={plan}
        changedFiles={2}
        addedLines={12}
        removedLines={3}
        workspace="agent-evolution-master"
        workspacePath="E:\\GitHub\\我的项目\\agent-evolution-master"
        rightOpen
        rightAvailable
        onOpenPlan={onOpenPlan}
        onOpenChanges={onOpenChanges}
        onToggleRight={() => undefined}
      />,
    );

    expect(mounted.container.querySelector('.task-bar-title')?.textContent).toBe(goal.text);
    expect(mounted.container.querySelector('[data-testid="task-bar-state"]')?.textContent).toContain(
      '正在做：把保存按钮接到 /api/settings',
    );
    expect(mounted.container.textContent).toContain('1/3');
    expect(mounted.container.textContent).toContain('+12');
    expect(mounted.container.textContent).toContain('−3');

    // Facts are readouts; the one action slot follows from them. Here the
    // changes outrank the plan, so "查看改动" is the only button.
    expect(mounted.container.querySelector('.task-bar-fact-button')).toBeNull();
    const action = mounted.container.querySelector<HTMLButtonElement>('.task-bar-action');
    expect(action?.textContent).toBe('查看改动');
    interact(() => action?.click());
    expect(onOpenChanges).toHaveBeenCalledTimes(1);
    expect(onOpenPlan).not.toHaveBeenCalled();

    mounted.unmount();
  });

  it('makes the plan the one action when there is a plan but no change to inspect', () => {
    const onOpenPlan = vi.fn();
    const mounted = mount(
      <TaskBar
        title="设置页改造"
        goal={goal}
        status="idle"
        tone="good"
        plan={plan}
        changedFiles={0}
        addedLines={0}
        removedLines={0}
        workspace="agent-evolution-master"
        rightOpen
        rightAvailable
        onOpenPlan={onOpenPlan}
        onToggleRight={() => undefined}
      />,
    );

    expect(mounted.container.textContent).toContain('1/3');
    const action = mounted.container.querySelector<HTMLButtonElement>('.task-bar-action');
    expect(action?.textContent).toBe('打开计划');
    interact(() => action?.click());
    expect(onOpenPlan).toHaveBeenCalledTimes(1);

    mounted.unmount();
  });

  it('does not print the session title twice when there is no goal, and offers the workspace instead', () => {
    const onToggleRight = vi.fn();
    const mounted = mount(
      <TaskBar
        title="未命名会话"
        goal={null}
        status="idle"
        tone="good"
        plan={null}
        changedFiles={0}
        addedLines={0}
        removedLines={0}
        workspace="agent-evolution-master"
        rightOpen={false}
        rightAvailable
        onOpenPlan={() => undefined}
        onToggleRight={onToggleRight}
      />,
    );

    expect(mounted.container.querySelector('.task-bar-title')?.textContent).toBe('还没有记录目标');
    expect(mounted.container.querySelector('.task-bar-title')?.getAttribute('title')).toBe('未命名会话');
    expect(mounted.container.querySelector('[data-testid="task-bar-state"]')?.textContent).toContain(
      '准备开始',
    );
    // An empty evidence row is not a fact: the facts row is absent.
    expect(mounted.container.querySelector('.task-bar-facts')).toBeNull();

    const action = mounted.container.querySelector<HTMLButtonElement>('.task-bar-action');
    expect(action?.textContent).toBe('展开工作现场');
    interact(() => action?.click());
    expect(onToggleRight).toHaveBeenCalledTimes(1);

    mounted.unmount();
  });

  it('does not offer to open a plan the narrow layout cannot show', () => {
    const mounted = mount(
      <TaskBar
        title="窄窗会话"
        goal={null}
        status="running"
        tone="busy"
        plan={plan}
        changedFiles={0}
        addedLines={0}
        removedLines={0}
        workspace=""
        rightOpen={false}
        rightAvailable={false}
        onOpenPlan={() => undefined}
        onToggleRight={() => undefined}
      />,
    );

    // The plan itself stays visible in the transcript's PlanStrip; the task
    // bar prints it as a fact, not as a button whose click would reveal nothing.
    expect(mounted.container.querySelector('.task-bar-action')).toBeNull();
    expect(mounted.container.querySelector('.task-bar-fact-button')).toBeNull();
    expect(mounted.container.textContent).toContain('1/3');
    mounted.unmount();
  });

  it('does not offer to expand a workspace the narrow layout cannot show', () => {
    const mounted = mount(
      <TaskBar
        title="窄窗会话"
        goal={null}
        status="idle"
        tone="good"
        plan={null}
        changedFiles={0}
        addedLines={0}
        removedLines={0}
        workspace=""
        rightOpen={false}
        rightAvailable={false}
        onOpenPlan={() => undefined}
        onToggleRight={() => undefined}
      />,
    );

    expect(mounted.container.querySelector('.task-bar-action')).toBeNull();
    mounted.unmount();
  });

  it('does not call a completed turn done while its own plan is unfinished', () => {
    const mounted = mount(
      <TaskBar
        title="真实会话"
        goal={goal}
        status="idle"
        lastTurnReason="completed"
        tone="muted"
        plan={plan}
        changedFiles={1}
        addedLines={3}
        removedLines={1}
        workspace="agent-evolution-master"
        rightOpen
        rightAvailable
        onOpenPlan={() => undefined}
        onOpenChanges={() => undefined}
        onToggleRight={() => undefined}
      />,
    );

    expect(mounted.container.querySelector('[data-testid="task-bar-state"]')?.textContent).toContain(
      '本轮结束，计划未完成',
    );
    // The change is still a fact, and it still outranks the plan as the one action.
    expect(mounted.container.querySelector('.task-bar-action')?.textContent).toBe('查看改动');
    mounted.unmount();
  });

  it('does not read a failed turn as ready to start', () => {
    // `turn/end` returns the stream to idle; the error row is the only fact
    // that says this idle is a failure, not an empty log.
    const mounted = mount(
      <TaskBar
        title="真实会话"
        goal={goal}
        status="idle"
        lastTurnReason="error"
        tone="bad"
        plan={null}
        changedFiles={0}
        addedLines={0}
        removedLines={0}
        workspace="agent-evolution-master"
        rightOpen
        rightAvailable
        onOpenPlan={() => undefined}
        onToggleRight={() => undefined}
      />,
    );

    expect(mounted.container.querySelector('[data-testid="task-bar-state"]')?.textContent).toContain(
      '上一轮失败',
    );
    expect(mounted.container.querySelector('[data-testid="task-bar-state"]')?.className).toContain(
      'task-bar-state-bad',
    );
    mounted.unmount();
  });

  it('says a stopped turn stopped, not that it is ready to start', () => {
    const mounted = mount(
      <TaskBar
        title="真实会话"
        goal={goal}
        status="idle"
        lastTurnReason="cancelled"
        tone="muted"
        plan={null}
        changedFiles={0}
        addedLines={0}
        removedLines={0}
        workspace="agent-evolution-master"
        rightOpen
        rightAvailable
        onOpenPlan={() => undefined}
        onToggleRight={() => undefined}
      />,
    );

    expect(mounted.container.querySelector('[data-testid="task-bar-state"]')?.textContent).toContain(
      '上一轮已停止',
    );
    mounted.unmount();
  });
});
