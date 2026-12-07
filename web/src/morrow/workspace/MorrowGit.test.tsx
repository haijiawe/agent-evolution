// 改动面板：五条要证明的事实 —— 列表按服务端顺序画、选中一行才去要那一份差异、
// 差异按行首着色、读失败显示原文而不是一张空表、超过渲染上限时说清楚截断了。
// 另外两条同样会被用户看见：历史这一格没有数据源必须如实说明，二进制文件不能被渲染成乱码。
import { describe, expect, it, vi } from 'vitest';
import { MorrowGit } from './MorrowGit';
import { DEMO_PRIMARY_ID, demoModel } from '../shared/demo';
import type { GitChange, GitFileDiff } from '../../api/core/client';
import { interact, mount, waitFor } from '../../test/render';

/** 面板只从模型里读一个字段：这是哪个会话。其余用 demo 模型的现成值。 */
const MODEL = demoModel(DEMO_PRIMARY_ID);
const SESSION = MODEL.activeSessionId ?? '';

function change(path: string, over: Partial<GitChange> = {}): GitChange {
  return { path, status: 'modified', additions: 1, deletions: 1, ...over };
}

function diffOf(path: string, text: string, over: Partial<GitFileDiff> = {}): GitFileDiff {
  return { path, status: 'modified', text, truncated: false, ...over };
}

/** 一个最小的 unified diff：文件头、hunk 头、增、删、上下文、git 元信息各一行。 */
const SAMPLE_DIFF = [
  'diff --git a/src/a.ts b/src/a.ts',
  'index 1111111..2222222 100644',
  '--- a/src/a.ts',
  '+++ b/src/a.ts',
  '@@ -1,3 +1,3 @@',
  ' const keep = 1;',
  '-const before = 2;',
  '+const after = 2;',
].join('\n');

function mountPanel(overrides: {
  listChanges?: (sessionId: string) => Promise<GitChange[]>;
  readDiff?: (sessionId: string, path: string) => Promise<GitFileDiff>;
  revert?: (sessionId: string, path: string) => Promise<{ path: string; bytes: number; sha256: string }>;
} = {}) {
  const listChanges = overrides.listChanges ?? vi.fn(async () => []);
  const readDiff = overrides.readDiff ?? vi.fn(async (_session: string, path: string) => diffOf(path, ''));
  return {
    listChanges,
    readDiff,
    view: mount(
      <MorrowGit model={MODEL} onClose={() => undefined} listChanges={listChanges} readDiff={readDiff} />,
    ),
  };
}

/** 按可见文字点一个按钮：面板里的 tab 与确认条都是按钮，靠文字找最贴近用户动作。 */
function clickText(container: HTMLElement, label: string): void {
  const button = Array.from(container.querySelectorAll<HTMLButtonElement>('button')).find(
    (node) => (node.textContent ?? '').trim().startsWith(label),
  );
  if (button === undefined) throw new Error('missing button: ' + label);
  interact(() => button.click());
}

describe('MorrowGit', () => {
  it('renders the change list in the order the server sent it', async () => {
    // 故意倒着给：服务端按 path 排过序，界面再排一次就是第二个真相。
    const { view } = mountPanel({
      listChanges: vi.fn(async () => [
        change('src/z.ts'),
        change('src/m.ts', { status: 'added', additions: 12, deletions: 0 }),
        change('src/a.ts', { status: 'untracked' }),
      ]),
    });
    await waitFor(() => view.container.querySelectorAll('.mo-git-row').length === 3);

    const paths = Array.from(view.container.querySelectorAll('.mo-git-path')).map(
      (node) => node.textContent ?? '',
    );
    expect(paths).toEqual(['src/z.ts', 'src/m.ts', 'src/a.ts']);

    // 每行都要有状态词与 +N −M，缺一样读者就得自己去猜。
    const added = view.container.querySelectorAll<HTMLElement>('.mo-git-row')[1];
    const text = added?.textContent ?? '';
    expect(text).toContain('新增');
    expect(text).toContain('+12');
    expect(text).toContain('−0');
    view.unmount();
  });

  it('only asks for a diff once a row is selected', async () => {
    const readDiff = vi.fn(async (_session: string, path: string) => diffOf(path, SAMPLE_DIFF));
    const { view } = mountPanel({
      listChanges: vi.fn(async () => [change('src/a.ts'), change('src/b.ts')]),
      readDiff,
    });
    await waitFor(() => view.container.querySelectorAll('.mo-git-row').length === 2);

    // 列表本身不许顺带把每个文件的差异都拉下来：一份 diff 可能有一兆字节。
    expect(readDiff).not.toHaveBeenCalled();
    expect(view.container.querySelector('.mo-git-hint')?.textContent).toContain('选择一个文件查看差异');

    const rows = Array.from(view.container.querySelectorAll<HTMLButtonElement>('.mo-git-file'));
    interact(() => rows[1]?.click());
    await waitFor(() => view.container.querySelectorAll('.mo-git-line').length > 0);

    expect(readDiff).toHaveBeenCalledTimes(1);
    expect(readDiff).toHaveBeenCalledWith(SESSION, 'src/b.ts');
    view.unmount();
  });

  it('colours diff lines by their prefix', async () => {
    const { view } = mountPanel({
      listChanges: vi.fn(async () => [change('src/a.ts')]),
      readDiff: vi.fn(async () => diffOf('src/a.ts', SAMPLE_DIFF)),
    });
    await waitFor(() => view.container.querySelectorAll('.mo-git-row').length === 1);
    const row = view.container.querySelector<HTMLButtonElement>('.mo-git-file');
    if (row === null) throw new Error('missing row');
    interact(() => row.click());
    await waitFor(() => view.container.querySelectorAll('.mo-git-line').length === 8);

    const lines = Array.from(view.container.querySelectorAll<HTMLElement>('.mo-git-line'));
    const kindOf = (index: number): string => {
      const line = lines[index];
      if (line === undefined) throw new Error('missing line ' + String(index));
      return (line.className.match(/is-(\w+)/) ?? ['', ''])[1] ?? '';
    };
    // +++ / --- 是文件头，不是一行新增和一行删除：判断顺序反了这里会先红。
    expect(kindOf(2)).toBe('file');
    expect(kindOf(3)).toBe('file');
    expect(kindOf(4)).toBe('hunk');
    expect(kindOf(5)).toBe('ctx');
    expect(kindOf(6)).toBe('del');
    expect(kindOf(7)).toBe('add');
    // git 自己的元信息行既不是内容也不是增删，染成上下文色会被读者搜出来。
    expect(kindOf(0)).toBe('meta');
    expect(kindOf(1)).toBe('meta');
    expect(lines[3]?.textContent).toBe('+++ b/src/a.ts');
    expect(lines[7]?.textContent).toBe('+const after = 2;');
    view.unmount();
  });

  it('shows the failure text instead of an empty list', async () => {
    const { view } = mountPanel({
      listChanges: vi.fn(async () => {
        throw new Error('connection reset');
      }),
    });
    await waitFor(() => view.container.querySelector('.mo-git-error') !== null);

    const text = view.container.textContent ?? '';
    // 后端的话比界面自己的兜底句有用，所以原文必须出现在屏幕上。
    expect(text).toContain('connection reset');
    // 「没读到」绝不能画成「工作区是干净的」：空列表和读失败是两件相反的事。
    expect(view.container.querySelector('.mo-git-list')).toBeNull();
    expect(view.container.querySelector('.mo-canvas-empty')).toBeNull();
    // 空态那一整块（虚线框 + 「工作区没有改动」标题）一个元素都不许出现：读失败和
    // 「干净」在画面上必须是两种东西，而不是同一句话加一行小字。
    expect(view.container.querySelector('.mo-canvas-empty-title')).toBeNull();
    // 失败可以说「这不代表没改动」，但只能出现在错误块里，不能顶替错误本身。
    expect(view.container.querySelector('.mo-git-error')?.textContent ?? '').toContain('读不到改动列表');
    view.unmount();
  });

  it('treats an empty list as a fact, not as a failure', async () => {
    const { view } = mountPanel({ listChanges: vi.fn(async () => []) });
    await waitFor(() => view.container.querySelector('.mo-canvas-empty') !== null);

    const text = view.container.textContent ?? '';
    expect(text).toContain('工作区没有改动');
    expect(view.container.querySelector('.mo-git-error')).toBeNull();
    view.unmount();
  });

  it('says how much of an over-long diff it rendered', async () => {
    const long = ['--- a/big.txt', '+++ b/big.txt', '@@ -1,6005 +1,6005 @@']
      .concat(Array.from({ length: 6005 }, (_unused, index) => '+line ' + String(index)))
      .join('\n');
    const { view } = mountPanel({
      listChanges: vi.fn(async () => [change('big.txt')]),
      readDiff: vi.fn(async () => diffOf('big.txt', long)),
    });
    await waitFor(() => view.container.querySelectorAll('.mo-git-row').length === 1);
    const row = view.container.querySelector<HTMLButtonElement>('.mo-git-file');
    if (row === null) throw new Error('missing row');
    interact(() => row.click());
    await waitFor(() => view.container.querySelector('.mo-git-note') !== null);

    // 6000 是渲染上限，不是服务端的上限：两者都截断，但说的是两句话。
    expect(view.container.querySelectorAll('.mo-git-line').length).toBe(6000);
    expect(view.container.textContent ?? '').toContain('界面仅渲染前 6000 行');
    view.unmount();
  });

  it('describes a binary file instead of painting its bytes', async () => {
    const { view } = mountPanel({
      listChanges: vi.fn(async () => [change('logo.png')]),
      readDiff: vi.fn(async () =>
        diffOf('logo.png', '--- a/logo.png\n+++ b/logo.png\nBinary files a/logo.png and b/logo.png differ'),
      ),
    });
    await waitFor(() => view.container.querySelectorAll('.mo-git-row').length === 1);
    const row = view.container.querySelector<HTMLButtonElement>('.mo-git-file');
    if (row === null) throw new Error('missing row');
    interact(() => row.click());
    await waitFor(() => view.container.querySelector('.mo-git-note') !== null);

    expect(view.container.textContent ?? '').toContain('二进制文件');
    view.unmount();
  });

  it('offers no revert for a file git never committed, only a sentence', async () => {
    const { view } = mountPanel({
      listChanges: vi.fn(async () => [change('src/new.ts', { status: 'untracked' })]),
      readDiff: vi.fn(async () => diffOf('src/new.ts', SAMPLE_DIFF)),
    });
    await waitFor(() => view.container.querySelectorAll('.mo-git-row').length === 1);
    const row = view.container.querySelector<HTMLButtonElement>('.mo-git-file');
    if (row === null) throw new Error('missing row');
    interact(() => row.click());
    await waitFor(() => view.container.querySelectorAll('.mo-git-line').length > 0);

    // 服务端对这种文件只会 409：画一个按下去只会报错的按钮，比不画更糟。
    const head = view.container.querySelector('.mo-git-diff-head');
    expect(head?.querySelector('.mo-git-action')).toBeNull();
    expect(view.container.textContent ?? '').toContain('还没被 git 跟踪');
    view.unmount();
  });

  it('reverts only after the confirmation is pressed, then re-reads the list', async () => {
    const revert = vi.fn(async (_session: string, path: string) => ({ path, bytes: 12, sha256: 'ab' }));
    const listChanges = vi.fn(async () => [change('src/a.ts')]);
    const view = mount(
      <MorrowGit
        model={MODEL}
        onClose={() => undefined}
        listChanges={listChanges}
        readDiff={vi.fn(async () => diffOf('src/a.ts', SAMPLE_DIFF))}
        revert={revert}
      />,
    );
    await waitFor(() => view.container.querySelectorAll('.mo-git-row').length === 1);
    const row = view.container.querySelector<HTMLButtonElement>('.mo-git-file');
    if (row === null) throw new Error('missing row');
    interact(() => row.click());
    await waitFor(() => view.container.querySelectorAll('.mo-git-line').length > 0);

    // 第一下只问不做：这是面板上唯一会丢东西的按钮。
    clickText(view.container, '恢复');
    await waitFor(() => view.container.querySelector('.mo-git-confirm') !== null);
    expect(revert).not.toHaveBeenCalled();

    clickText(view.container, '确定恢复');
    await waitFor(() => revert.mock.calls.length === 1);
    expect(revert).toHaveBeenCalledWith(SESSION, 'src/a.ts');
    // 恢复之后列表已经不是刚才的样子，必须重读，否则屏幕留着一条已经不存在的改动。
    await waitFor(() => listChanges.mock.calls.length === 2);
    await waitFor(() => (view.container.textContent ?? '').includes('恢复到已提交的版本'));
    view.unmount();
  });

  it('admits the history tab has no data source, instead of drawing a timeline', async () => {
    const { view } = mountPanel({ listChanges: vi.fn(async () => [change('src/a.ts')]) });
    await waitFor(() => view.container.querySelectorAll('.mo-git-row').length === 1);

    clickText(view.container, '历史');
    const text = view.container.textContent ?? '';
    expect(text).toContain('后端没有提供提交历史');
    // 假时间线的形状：一条都没有。宁可空着，也不编一条没人能核对的提交。
    expect(view.container.querySelectorAll('.mo-git-row').length).toBe(0);
  });
});
