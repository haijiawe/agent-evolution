// 搜索面板：五条判据，都是 crates/server/src/workspace_route.rs 的 `search` 契约在界面上的投影。
//
//   * 输入后防抖只发一次请求（每敲一个字母发一次，最后回来的多半是上一个词的答案）；
//   * 命中按文件分组，每行带行号；
//   * 命中词高亮，而且高亮的是**产生这批结果**的那个词；
//   * 空结果与读失败说的不是同一句话（把「没读到」读成「没有」，这块面板就没有意义）；
//   * 截断时补一句（「命中 M 条」不是全部）。
import { describe, expect, it, vi } from 'vitest';
import { MorrowSearch, type SearchApi } from './MorrowSearch';
import { demoModel } from '../shared/demo';
import type { MorrowShellModel } from '../shared/types';
import type { WorkspaceSearch } from '../../api/core/client';
import { interact, mount, type Mounted, typeInto, waitFor } from '../../test/render';

const SESSION = 'demo-morrow';

function report(overrides: Partial<WorkspaceSearch> = {}): WorkspaceSearch {
  return { query: 'needle', files: 12, truncated: false, hits: [], ...overrides };
}

function hit(path: string, line: number, text: string, column = 1) {
  return { path, line, column, text };
}

function searchApi(next: WorkspaceSearch | (() => Promise<WorkspaceSearch>)): SearchApi {
  return {
    searchWorkspace:
      typeof next === 'function' ? vi.fn(next) : vi.fn(async () => next),
  };
}

/** 演示模型删掉两个字段就是「没有会话」和「没有工作区」，两种都是真实存在的情况。 */
function model(overrides: Partial<MorrowShellModel> = {}): MorrowShellModel {
  return { ...demoModel(SESSION), ...overrides };
}

function calls(api: SearchApi): number {
  return (api.searchWorkspace as ReturnType<typeof vi.fn>).mock.calls.length;
}

function input(view: Mounted): HTMLInputElement {
  const element = view.container.querySelector<HTMLInputElement>('.mo-srch-input');
  if (element === null) throw new Error('missing search input');
  return element;
}

describe('MorrowSearch', () => {
  it('sends exactly one request after the typing stops, and none for an empty box', async () => {
    const api = searchApi(report());
    const view = mount(<MorrowSearch model={model()} source={api} onClose={() => undefined} />);

    // 空查询服务端回 400，界面不发：4 个字符连打一次，只该出现一个请求。
    typeInto(input(view), 'n');
    typeInto(input(view), 'ne');
    typeInto(input(view), 'nee');
    typeInto(input(view), 'needle');
    await waitFor(() => calls(api) === 1);
    // 再等一个防抖窗口，确认没有第二次：只剩最后一次输入的那一个关键词。
    await new Promise((resolve) => setTimeout(resolve, 220));
    expect(calls(api)).toBe(1);
    expect(api.searchWorkspace).toHaveBeenCalledWith(SESSION, 'needle');
    view.unmount();
  });

  it('groups hits by file and shows the line number of each hit', async () => {
    const api = searchApi(
      report({
        files: 214,
        hits: [
          hit('crates/core/src/event.rs', 124, 'pub const FILE_REVERT: EventType', 11),
          hit('crates/core/src/event.rs', 130, 'pub const FILE_REVERT_END: EventType', 11),
          hit('web/src/api/core/client.ts', 9, '// the frozen wire contract'),
        ],
      }),
    );
    const view = mount(<MorrowSearch model={model()} source={api} onClose={() => undefined} />);
    typeInto(input(view), 'revert');
    await waitFor(() => view.container.querySelectorAll('.mo-srch-file').length === 2);

    const files = Array.from(view.container.querySelectorAll('.mo-srch-file'));
    // 分组标题只有文件名：整条路径在 360px 里会被挤成省略号。
    expect(files[0]?.querySelector('.mo-srch-file-name')?.textContent).toBe('event.rs');
    expect(files[1]?.querySelector('.mo-srch-file-name')?.textContent).toBe('client.ts');
    const lines = Array.from(files[0]?.querySelectorAll('.mo-srch-lineno') ?? []).map(
      (node) => node.textContent,
    );
    expect(lines).toEqual(['124', '130']);
    view.unmount();
  });

  it('highlights the matching word with the query that produced the results', async () => {
    const api = searchApi(report({ query: 'revert', hits: [hit('a/b.rs', 3, 'let x = Revert::now();')] }));
    const view = mount(<MorrowSearch model={model()} source={api} onClose={() => undefined} />);
    typeInto(input(view), 'revert');
    await waitFor(() => view.container.querySelector('mark') !== null);

    // 服务端大小写不敏感地匹配，界面高亮的就是它匹配到的那一段（原文大小写）。
    expect(view.container.querySelector('mark')?.textContent).toBe('Revert');
    expect(view.container.querySelector('.mo-srch-text')?.textContent).toBe('let x = Revert::now();');
    view.unmount();
  });

  it('says "nothing found" and "could not search" in two different ways', async () => {
    const empty = searchApi(report({ files: 214, hits: [] }));
    const zero = mount(<MorrowSearch model={model()} source={empty} onClose={() => undefined} />);
    typeInto(input(zero), 'needle');
    await waitFor(() => zero.container.querySelector('.mo-srch-empty') !== null);
    // 零命中要带上「扫了多少个文件」：那句才是「确实没有」而不是「没扫到」的证据。
    expect(zero.container.textContent ?? '').toContain('扫描 214 个文件，命中 0 条');
    expect(zero.container.querySelector('.mo-srch-error')).toBeNull();
    zero.unmount();

    const failing = searchApi(async () => {
      throw new Error('工作区读不了');
    });
    const broken = mount(<MorrowSearch model={model()} source={failing} onClose={() => undefined} />);
    typeInto(input(broken), 'needle');
    await waitFor(() => broken.container.querySelector('.mo-srch-error') !== null);
    const text = broken.container.textContent ?? '';
    expect(text).toContain('搜索失败');
    expect(text).toContain('工作区读不了');
    // 读失败不许画成空结果：两者的画面必须能分开。
    expect(broken.container.querySelector('.mo-srch-empty')).toBeNull();
    expect(broken.container.querySelector('.mo-srch-file')).toBeNull();
    expect(broken.container.querySelector('.mo-srch-stats')).toBeNull();
    broken.unmount();
  });

  it('adds the truncation sentence when the answer is incomplete', async () => {
    const api = searchApi(report({ files: 20000, truncated: true, hits: [hit('a.rs', 1, 'needle')] }));
    const view = mount(<MorrowSearch model={model()} source={api} onClose={() => undefined} />);
    typeInto(input(view), 'needle');
    await waitFor(() => view.container.querySelector('.mo-srch-truncated') !== null);
    expect(view.container.querySelector('.mo-srch-stats')?.textContent).toContain(
      '扫描 20000 个文件，命中 1 条',
    );
    expect(view.container.querySelector('.mo-srch-truncated')?.textContent).toContain('已截断');
    view.unmount();
  });

  it('does not search before a session is open', () => {
    const api = searchApi(report());
    const view = mount(
      <MorrowSearch
        model={model({ activeSessionId: null })}
        source={api}
        onClose={() => undefined}
      />,
    );
    // 没有会话就没有工作区：这不是「没有命中」，所以一个请求也不发。
    expect(calls(api)).toBe(0);
    expect(input(view).disabled).toBe(true);
    expect(view.container.textContent ?? '').toContain('没有可以搜索的会话');
    interact(() => input(view).click());
    view.unmount();
  });
});
