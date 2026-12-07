// 计划面板：验收判据都是 api.md §4.35/§4.36 在界面上的投影。
//
//   * 没有计划（{"todos":[],"updatedAtSeq":0}）是一句陈述，不是错误块；
//   * 有数据时三种状态分别渲染，顶部给出进度；
//   * state=running 的条目写明「日志里没有这次调用的结果」，不画成成功；
//   * 读失败照抄后端原文，而且绝不画成「没有计划」；
//   * 加载中和空态说的不是同一句话；onClose 真的被调用。
import { describe, expect, it, vi } from 'vitest';
import {
  activityStateText,
  MorrowTodos,
  planSummary,
  todoStatusClass,
  todoStatusText,
  type TodosApi,
} from './MorrowTodos';
import { demoModel } from '../shared/demo';
import type { MorrowShellModel } from '../shared/types';
import type { Activity, ActivityCall, Plan } from '../../api/core/client';
import { interact, mount, waitFor } from '../../test/render';

const SESSION = 'demo-morrow';

function model(overrides: Partial<MorrowShellModel> = {}): MorrowShellModel {
  return { ...demoModel(SESSION), ...overrides };
}

/** 一个马上有答案的数据源；两边分开给，方便只让一边失败。 */
function source(plan: Plan, activity: Activity): TodosApi {
  return {
    todos: vi.fn(async () => plan),
    activity: vi.fn(async () => activity),
  };
}

const NO_PLAN: Plan = { todos: [], updatedAtSeq: 0 };
const NO_ACTIVITY: Activity = { calls: [] };

function call(overrides: Partial<ActivityCall> = {}): ActivityCall {
  return {
    callId: 'call_01',
    tool: 'fs.read',
    state: 'ok',
    turn: 3,
    seq: 42,
    ...overrides,
  };
}

describe('MorrowTodos', () => {
  it('reads {"todos":[],"updatedAtSeq":0} as a statement, not an error block', async () => {
    const api = source(NO_PLAN, NO_ACTIVITY);
    const view = mount(<MorrowTodos model={model()} source={api} onClose={() => undefined} />);
    await waitFor(() => view.container.querySelector('.mo-todos-none') !== null);

    expect(api.todos).toHaveBeenCalledWith(SESSION);
    expect(api.activity).toHaveBeenCalledWith(SESSION, 100);
    const text = view.container.textContent ?? '';
    expect(text).toContain('这个会话还没有写过计划');
    // 陈述与故障必须是两个画面：空列表被画进错误块，读者会去找一个不存在的 bug。
    expect(view.container.querySelector('.mo-todos-error')).toBeNull();
    expect(text).not.toContain('读不到');
    view.unmount();
  });

  it('renders the three plan statuses and the activity in seq order', async () => {
    const plan: Plan = {
      todos: [
        { text: '读日志', status: 'completed' },
        { text: '写路由', status: 'in_progress' },
        { text: '跑测试', status: 'pending' },
      ],
      updatedAtSeq: 12,
    };
    const activity: Activity = {
      calls: [call({ seq: 51, callId: 'call_02', tool: 'fs.write' }), call()],
    };
    const view = mount(<MorrowTodos model={model()} source={source(plan, activity)} onClose={() => undefined} />);
    await waitFor(() => view.container.querySelector('.mo-todos-list') !== null);

    const text = view.container.textContent ?? '';
    expect(text).toContain('第 1 / 3 步已完成 · 1 进行中');
    expect(text).toContain('计划来自日志第 12 行');
    const items = Array.from(view.container.querySelectorAll('.mo-todos-item'));
    expect(items).toHaveLength(3);
    const [done, active, pending] = items;
    expect(done?.className).toContain('is-done');
    expect(done?.textContent).toContain('已完成');
    expect(active?.className).toContain('is-active');
    expect(active?.textContent).toContain('进行中');
    expect(pending?.className).toContain('is-pending');
    expect(pending?.textContent).toContain('待办');
    const names = [...view.container.querySelectorAll('.mo-todos-tool')].map((n) => n.textContent);
    expect(names).toEqual(['fs.write', 'fs.read']);
    view.unmount();
  });

  it('says the log has no result for a running call, and never calls it success', async () => {
    const plan: Plan = { todos: [{ text: '跑测试', status: 'pending' }], updatedAtSeq: 4 };
    const activity: Activity = { calls: [call({ state: 'running', seq: 9 })] };
    const view = mount(<MorrowTodos model={model()} source={source(plan, activity)} onClose={() => undefined} />);
    await waitFor(() => view.container.querySelector('.mo-todos-call') !== null);

    const running = view.container.querySelector('.mo-todos-call');
    expect(running?.className).toContain('is-running');
    expect(running?.textContent).toContain('日志里没有这次调用的结果');
    expect(running?.textContent).toContain('运行中');
    expect(view.container.textContent).not.toContain('成功');
    view.unmount();
  });

  it('copies the backend原文 on read failure and never calls it "no plan"', async () => {
    const api: TodosApi = {
      todos: vi.fn(async () => {
        throw new Error('log_read_failed: 会话日志读坏了');
      }),
      activity: vi.fn(async () => NO_ACTIVITY),
    };
    const view = mount(<MorrowTodos model={model()} source={api} onClose={() => undefined} />);
    await waitFor(() => view.container.querySelector('.mo-todos-error') !== null);

    const text = view.container.textContent ?? '';
    expect(text).toContain('读不到这个会话的计划');
    expect(text).toContain('log_read_failed: 会话日志读坏了');
    // 读失败不许画成空态：那会把「没读到」读成「没有计划」。
    expect(view.container.querySelector('.mo-todos-none')).toBeNull();
    expect(text).not.toContain('还没有写过计划');
    view.unmount();
  });

  it('says something different while loading than when there is no plan', async () => {
    const loadingApi: TodosApi = {
      todos: vi.fn(() => new Promise<Plan>(() => undefined)),
      activity: vi.fn(() => new Promise<Activity>(() => undefined)),
    };
    const loading = mount(<MorrowTodos model={model()} source={loadingApi} onClose={() => undefined} />);
    const loadingText = loading.container.textContent ?? '';
    expect(loading.container.querySelector('.mo-todos-loading')?.textContent).toContain('正在读取计划');
    expect(loading.container.querySelector('.mo-todos-none')).toBeNull();
    expect(loadingText).not.toContain('还没有写过计划');
    loading.unmount();

    const none = mount(<MorrowTodos model={model()} source={source(NO_PLAN, NO_ACTIVITY)} onClose={() => undefined} />);
    await waitFor(() => none.container.querySelector('.mo-todos-none') !== null);
    expect(none.container.querySelector('.mo-todos-loading')).toBeNull();
    expect(none.container.textContent ?? '').not.toBe(loadingText);
    none.unmount();
  });

  it('keeps the panel root shape and calls onClose', () => {
    let closed = 0;
    const view = mount(
      <MorrowTodos
        model={model()}
        source={source(NO_PLAN, NO_ACTIVITY)}
        onClose={() => {
          closed += 1;
        }}
      />,
    );
    expect(view.container.querySelector('section.mo-canvas-track')?.getAttribute('aria-label')).toBe('计划');
    interact(() => (view.container.querySelector('.mo-canvas-close') as HTMLButtonElement).click());
    expect(closed).toBe(1);
    view.unmount();
  });
});

describe('plan domain helpers', () => {
  it('keeps a known status word, and an unknown word unchanged', () => {
    expect(todoStatusText('completed')).toBe('已完成');
    expect(todoStatusText('in_progress')).toBe('进行中');
    expect(todoStatusText('pending')).toBe('待办');
    expect(todoStatusText('weird')).toBe('weird');
    expect(todoStatusClass('weird')).toBe('is-unknown');
  });

  it('reports the done count and the in-progress count without inventing data', () => {
    expect(planSummary({ todos: [], updatedAtSeq: 0 })).toBe('第 0 / 0 步已完成');
    expect(planSummary({ todos: [{ text: 'a', status: 'in_progress' }], updatedAtSeq: 1 })).toBe(
      '第 0 / 1 步已完成 · 1 进行中',
    );
  });

  it('names running as unknown, not success', () => {
    expect(activityStateText('ok')).toBe('成功');
    expect(activityStateText('error')).toBe('失败');
    expect(activityStateText('running')).toBe('运行中');
  });
});