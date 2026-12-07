// 进展浮窗的验收：数据真的来自四条 GET，四态分开，胶囊/明细的展开有效，
// 并且没有任何 Electron 跳转按钮。形状取自 crates/server/src/subagent_route.rs:51-95
// 与各路由已有的 client.ts 方法，不猜字段。
import { describe, expect, it, vi } from 'vitest';
import { MorrowProgress, type ProgressApi } from './MorrowProgress';
import type { Goal } from '../../api/delivery/goal';
import { interact, mount, waitFor } from '../../test/render';

function api(overrides: Partial<ProgressApi> = {}): ProgressApi {
  return {
    todos: vi.fn(async () => ({ todos: [], updatedAtSeq: 0 })),
    activity: vi.fn(async () => ({ calls: [] })),
    subagents: vi.fn(async () => ({ session: 's1', count: 0, subagents: [] })),
    getGoal: vi.fn(async () => null),
    ...overrides,
  };
}

function mounted(source: ProgressApi) {
  return mount(
    <MorrowProgress sessionId="s1" source={source} onClose={() => undefined} />,
  );
}

describe('MorrowProgress', () => {
  it('root has the fixed canvas-track shape and the pill toggles aria-expanded', () => {
    const view = mounted(api());
    const section = view.container.querySelector('section.mo-canvas-track');
    expect(section?.getAttribute('aria-label')).toBe('进展');
    const pill = view.container.querySelector<HTMLButtonElement>('.mo-progress-pill');
    if (pill === null) throw new Error('missing progress pill');
    expect(pill.getAttribute('aria-expanded')).toBe('true');
    interact(() => pill.click());
    expect(view.container.querySelector('.mo-progress-float')?.hasAttribute('hidden')).toBe(true);
    expect(pill.getAttribute('aria-expanded')).toBe('false');
    interact(() => pill.click());
    expect(view.container.querySelector('.mo-progress-float')?.hasAttribute('hidden')).toBe(false);
    expect(pill.getAttribute('aria-expanded')).toBe('true');
    view.unmount();
  });

  it('empty state is a statement, not an error', async () => {
    const view = mounted(api());
    await waitFor(() => (view.container.textContent ?? '').includes('这一轮没有计划、工具调用、子代理，也没有设定目标'));
    const text = view.container.textContent ?? '';
    expect(text).toContain('这一轮没有设定目标');
    expect(text).not.toContain('读不到');
    expect(view.container.querySelector('.mo-progress-error')).toBeNull();
    view.unmount();
  });

  it('shows loading before any route answers', () => {
    const pending: ProgressApi = {
      todos: () => new Promise(() => undefined),
      activity: () => new Promise(() => undefined),
      subagents: () => new Promise(() => undefined),
      getGoal: () => new Promise(() => undefined),
    };
    const view = mounted(pending);
    expect(view.container.querySelector('.mo-progress-loading')?.textContent).toContain('正在读取这一会话的进展');
    expect(view.container.textContent ?? '').not.toContain('这一轮没有计划');
    view.unmount();
  });

  it('reads all four routes and counts real todos, calls and subagents', async () => {
    const source = api({
      todos: vi.fn(async () => ({
        todos: [
          { text: '先做这个', status: 'completed' },
          { text: '正在做', status: 'in_progress' },
          { text: '还没做', status: 'pending' },
        ],
        updatedAtSeq: 12,
      })),
      activity: vi.fn(async () => ({ calls: [
        { callId: 'c1', tool: 'grep', state: 'ok', turn: 1, seq: 8 },
        { callId: 'c2', tool: 'read', state: 'ok', turn: 1, seq: 9 },
        { callId: 'c3', tool: 'bash', state: 'running', turn: 2, seq: 10 },
      ] })),
      subagents: vi.fn(async () => ({
        session: 's1', count: 2,
        subagents: [{
          sessionId: 'child-a', name: 'agent-1', mode: 'one-shot', path: 'lead/agent-1', depth: 1,
          timing: { settledMs: 1200, active: false, turns: 2 },
          children: [{
            sessionId: 'child-b', label: 'researcher', mode: 'continuable',
            path: 'lead/agent-1/researcher', depth: 2,
            diagnostic: { kind: 'unreadable', detail: 'bad envelope' }, children: [],
          }],
        }],
      })),
      getGoal: vi.fn(async (): Promise<Goal> => ({
        id: 'g1', text: '把进展面板接上', maxRounds: 5, rounds: 1, status: 'active', nextRound: 3,
      })),
    });
    const view = mounted(source);
    await waitFor(() => (view.container.textContent ?? '').includes('子代理 2 个'));
    const text = view.container.textContent ?? '';
    expect(source.todos).toHaveBeenCalledWith('s1');
    expect(source.activity).toHaveBeenCalledWith('s1', 100);
    expect(source.subagents).toHaveBeenCalledWith('s1');
    expect(source.getGoal).toHaveBeenCalledWith('s1');
    expect(text).toContain('把进展面板接上');
    expect(text).toContain('计划 3 项（1 完成）');
    expect(text).toContain('工具 3 次（running 1）');
    expect(text).toContain('子代理 2 个');
    view.unmount();
  });

  it('marks running calls separately inside the tool detail', async () => {
    const source = api({
      activity: vi.fn(async () => ({ calls: [
        { callId: 'c1', tool: 'grep', state: 'ok', turn: 1, seq: 8 },
        { callId: 'c2', tool: 'bash', state: 'running', turn: 2, seq: 9 },
        { callId: 'c3', tool: 'write', state: 'running', turn: 2, seq: 10 },
      ] })),
    });
    const view = mounted(source);
    await waitFor(() => (view.container.textContent ?? '').includes('工具 3 次（running 2）'));
    const cards = Array.from(view.container.querySelectorAll<HTMLButtonElement>('.mo-progress-stat-button'));
    const toolCard = cards.find((card) => (card.textContent ?? '').startsWith('工具'));
    if (toolCard === undefined) throw new Error('missing tool card');
    expect(toolCard.getAttribute('aria-expanded')).toBe('false');
    interact(() => toolCard.click());
    const detail = view.container.querySelector('.mo-progress-stat-detail')?.textContent ?? '';
    expect(detail).toContain('运行中的调用（running）');
    expect(detail).toContain('bash#c2');
    expect(detail).toContain('write#c3');
    expect(detail).not.toContain('grep#c1');
    view.unmount();
  });

  it('copies failure text verbatim and never degrades into the empty statement', async () => {
    const source = api({
      todos: vi.fn(async () => { throw new Error('todos table is corrupt: bad envelope'); }),
      activity: vi.fn(async () => { throw new Error('activity log unreadable'); }),
      subagents: vi.fn(async () => { throw new Error('subagent tree is missing'); }),
      getGoal: vi.fn(async () => { throw new Error('goal log read failed'); }),
    });
    const view = mounted(source);
    await waitFor(() => view.container.querySelectorAll('.mo-progress-error').length === 4);
    const text = view.container.textContent ?? '';
    for (const original of [
      'todos table is corrupt: bad envelope',
      'activity log unreadable',
      'subagent tree is missing',
      'goal log read failed',
    ]) expect(text).toContain(original);
    expect(view.container.querySelector('.mo-progress-empty')).toBeNull();
    expect(text).not.toContain('这一轮没有计划');
    view.unmount();
  });

  it('has no jump buttons such as open external, reveal artifact, studio or side chat', async () => {
    const view = mounted(api());
    await waitFor(() => (view.container.textContent ?? '').includes('这一轮没有计划'));
    const lower = (view.container.textContent ?? '').toLowerCase();
    for (const forbidden of ['open external', 'openexternal', 'reveal artifact', 'revealartifact', 'studio', 'side chat', 'sidechat']) {
      expect(lower).not.toContain(forbidden);
    }
    for (const button of Array.from(view.container.querySelectorAll('button'))) {
      // 只有状态切换与明细展开带 aria-expanded；收起按钮是面板自己的关闭控件。
      if (button.classList.contains('mo-progress-pill') || button.classList.contains('mo-progress-stat-button')) {
        expect(button.getAttribute('aria-expanded')).not.toBeNull();
      } else {
        expect(button.classList.contains('mo-canvas-close')).toBe(true);
      }
      expect(button.textContent ?? '').not.toMatch(/打开|跳转|外部|工作台|侧聊/i);
    }
    view.unmount();
  });
});
