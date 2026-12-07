// 跨会话查找面板：判据全部落在后端 SearchReport 契约上。
//
//   * 空输入不发请求；防抖后只发一次；
//   * 命中按会话分组，标题为空退回 sessionId，seq/类型/snippet 都可见；
//   * 高亮用服务端回声的 query，不用输入框此刻的值；
//   * 四态可区分：idle / 加载中 / 读失败 / 确实为空；
//   * 截断补一句，diagnostics 必须单独显示——被跳过的会话不是「不存在」。
import { describe, expect, it, vi } from 'vitest';
import { MorrowFind, type FindApi } from './MorrowFind';
import { demoModel } from '../shared/demo';
import type { MorrowShellModel } from '../shared/types';
import type { SearchReport } from '../../api/core/client';
import { flush, interact, mount, type Mounted, typeInto, waitFor } from '../../test/render';

function report(overrides: Partial<SearchReport> = {}): SearchReport {
  return {
    query: '登录',
    sessions: 12,
    truncated: false,
    hits: [],
    diagnostics: [],
    ...overrides,
  };
}

function hit(overrides: Partial<SearchReport['hits'][number]> = {}): SearchReport['hits'][number] {
  return {
    sessionId: 's_alpha',
    title: '登录改造',
    seq: 42,
    type: 'user/message',
    snippet: '这里讲到登录流程',
    turn: 1,
    ...overrides,
  };
}

function findApi(next: SearchReport | (() => Promise<SearchReport>)): FindApi {
  return {
    searchAll:
      typeof next === 'function' ? vi.fn(next) : vi.fn(async () => next),
  };
}

function model(overrides: Partial<MorrowShellModel> = {}): MorrowShellModel {
  return { ...demoModel('demo-morrow'), ...overrides };
}

function calls(api: FindApi): number {
  return (api.searchAll as ReturnType<typeof vi.fn>).mock.calls.length;
}

function input(view: Mounted): HTMLInputElement {
  const element = view.container.querySelector<HTMLInputElement>('.mo-find-input');
  if (element === null) throw new Error('missing find input');
  return element;
}

describe('MorrowFind', () => {
  it('does not request empty input and sends once after typing stops', async () => {
    const api = findApi(report());
    const view = mount(<MorrowFind model={model()} source={api} onClose={() => undefined} />);

    // 空串是服务端的 400，不是搜索条件；面板不该用一次失败证明「你没输入」。
    typeInto(input(view), '');
    expect(calls(api)).toBe(0);
    typeInto(input(view), '登');
    typeInto(input(view), '登录');
    await waitFor(() => calls(api) === 1);
    await new Promise((resolve) => setTimeout(resolve, 220));
    expect(calls(api)).toBe(1);
    expect(api.searchAll).toHaveBeenCalledWith('登录', 200);
    view.unmount();
  });

  it('groups hits by session and falls back to sessionId when title is empty', async () => {
    const api = findApi(
      report({
        hits: [
          hit(),
          hit({ seq: 43, type: 'assistant/message', snippet: '登录后的跳转' }),
          hit({ sessionId: 's_beta', title: '', seq: 7, snippet: '登录 again' }),
        ],
      }),
    );
    const view = mount(<MorrowFind model={model()} source={api} onClose={() => undefined} />);
    typeInto(input(view), '登录');
    await waitFor(() => view.container.querySelectorAll('.mo-find-session').length === 2);

    const groups = Array.from(view.container.querySelectorAll('.mo-find-session'));
    expect(groups[0]?.querySelector('.mo-find-session-title')?.textContent).toBe('登录改造');
    expect(groups[0]?.querySelectorAll('.mo-find-hit').length).toBe(2);
    expect(groups[0]?.textContent).toContain('42 · user/message');
    expect(groups[0]?.textContent).toContain('这里讲到登录流程');
    // 契约明确要求：title 为空时退回 sessionId，不许画成空白标题。
    expect(groups[1]?.querySelector('.mo-find-session-title')?.textContent).toBe('s_beta');
    view.unmount();
  });

  it('highlights with the query echoed by the server, not the current input', async () => {
    const api = findApi(report({ query: '登录', hits: [hit()] }));
    const view = mount(<MorrowFind model={model()} source={api} onClose={() => undefined} />);
    typeInto(input(view), '登录');
    await waitFor(() => view.container.querySelector('mark') !== null);
    // 结果回来之后又敲了两个字：防抖还没有触发下一次请求，高亮仍属于旧结果。
    typeInto(input(view), '登录之后');
    await flush();
    expect(view.container.querySelector('mark')?.textContent).toBe('登录');
    expect(calls(api)).toBe(1);
    view.unmount();
  });

  it('keeps loading, failure, empty, and idle visually distinct', async () => {
    const empty = findApi(report({ sessions: 12, hits: [] }));
    const zero = mount(<MorrowFind model={model()} source={empty} onClose={() => undefined} />);
    // 未输入时只有 idle，没有「没有找到」也没有统计行。
    expect(zero.container.querySelector('.mo-find-idle')).not.toBeNull();
    expect(zero.container.querySelector('.mo-find-loading')).toBeNull();
    expect(zero.container.querySelector('.mo-find-empty')).toBeNull();
    typeInto(input(zero), '登录');
    await waitFor(() => zero.container.querySelector('.mo-find-empty') !== null);
    // 确实扫过 12 个会话但没有命中，这句话不能和读失败共用。
    expect(zero.container.textContent ?? '').toContain('扫描 12 个会话，命中 0 条');
    expect(zero.container.querySelector('.mo-find-error')).toBeNull();
    zero.unmount();


    const pending = findApi(() => new Promise<SearchReport>(() => undefined));
    const loading = mount(<MorrowFind model={model()} source={pending} onClose={() => undefined} />);
    typeInto(input(loading), '登录');
    await waitFor(() => loading.container.querySelector('.mo-find-loading') !== null);
    expect(loading.container.querySelector('.mo-find-idle')).toBeNull();
    loading.unmount();
    const failing = findApi(async () => {
      throw new Error('搜索服务读不了');
    });
    const broken = mount(<MorrowFind model={model()} source={failing} onClose={() => undefined} />);
    typeInto(input(broken), '登录');
    await waitFor(() => broken.container.querySelector('.mo-find-error') !== null);
    const text = broken.container.textContent ?? '';
    expect(text).toContain('搜索失败');
    expect(text).toContain('搜索服务读不了');
    // 读失败不能画成空结果、分组或统计：那会把「没读到」说成「没有」。
    expect(broken.container.querySelector('.mo-find-empty')).toBeNull();
    expect(broken.container.querySelector('.mo-find-session')).toBeNull();
    expect(broken.container.querySelector('.mo-find-stats')).toBeNull();
    broken.unmount();
  });

  it('adds the truncation sentence when the answer is incomplete', async () => {
    const api = findApi(report({ sessions: 20000, truncated: true, hits: [hit()] }));
    const view = mount(<MorrowFind model={model()} source={api} onClose={() => undefined} />);
    typeInto(input(view), '登录');
    await waitFor(() => view.container.querySelector('.mo-find-truncated') !== null);
    expect(view.container.querySelector('.mo-find-stats')?.textContent).toContain(
      '扫描 20000 个会话，命中 1 条',
    );
    expect(view.container.querySelector('.mo-find-truncated')?.textContent).toContain('已截断');
    view.unmount();
  });

  it('renders diagnostics when some sessions could not be read', async () => {
    const api = findApi(
      report({
        hits: [hit()],
        diagnostics: ['某个 .jsonl 超过 32 MiB，未搜索'],
      }),
    );
    const view = mount(<MorrowFind model={model()} source={api} onClose={() => undefined} />);
    typeInto(input(view), '登录');
    await waitFor(() => view.container.querySelector('.mo-find-diagnostics') !== null);

    const block = view.container.querySelector('.mo-find-diagnostics');
    expect(block?.getAttribute('aria-label')).toBe('这些会话这次没读到');
    expect(block?.textContent).toContain('这些会话这次没读到');
    expect(block?.textContent).toContain('某个 .jsonl 超过 32 MiB，未搜索');
    // 诊断不是命中，也不是「这条会话里没有」：它单独成块，统计行仍只数真实命中。
    expect(view.container.querySelector('.mo-find-stats')?.textContent).toContain(
      '命中 1 条',
    );
    view.unmount();
  });

  it('retry after failure issues a second request', async () => {
    let attempt = 0;
    const api: FindApi = {
      searchAll: vi.fn(async () => {
        attempt += 1;
        if (attempt === 1) throw new Error('第一次失败');
        return report({ hits: [hit()] });
      }),
    };
    const view = mount(<MorrowFind model={model()} source={api} onClose={() => undefined} />);
    typeInto(input(view), '登录');
    await waitFor(() => view.container.querySelector('.mo-find-error') !== null);
    const retry = view.container.querySelector<HTMLButtonElement>('.mo-find-retry');
    if (retry === null) throw new Error('missing retry button');
    interact(() => retry.click());
    await waitFor(() => view.container.querySelector('.mo-find-session') !== null);
    expect(calls(api)).toBe(2);
    view.unmount();
  });
});
