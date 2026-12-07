// 文件树要证明五件事，每一条都是一次「画了就必须是真的」：
//   1. 根目录渲染得出来，而且只读了一层；
//   2. 点开一个目录才请求那一层（不预加载整棵树）；
//   3. 子目录展开后缩进确实变深（层级不是靠说的）；
//   4. 某一层失败只影响那个节点，别的行和已经展开的内容原样留着；
//   5. 深度到顶时给出说明，并且不再发请求 —— 无限展开会把一个 node_modules
//      变成一次 DoS。
// 另外钉住一条边界：文件行不可点，预览壳没有文件读取能力。
import { describe, expect, it, vi } from 'vitest';
import { MAX_DEPTH, MorrowFileTree } from './MorrowFileTree';
import type { DirListing, FileEntry } from '../../api/workspace/workbench';
import { interact, mount, waitFor } from '../../test/render';

const SESSION = 's1';

function listing(path: string, entries: FileEntry[]): DirListing {
  return { path, entries };
}

/** 一层目录的内容表 + 请求流水。路径是工作区相对路径，根目录是空串。 */
function treeOf(dirs: Record<string, FileEntry[]>) {
  const calls: string[] = [];
  const listFiles = vi.fn((_sessionId: string, path: string): Promise<DirListing> => {
    calls.push(path);
    const entries = dirs[path];
    if (entries === undefined) return Promise.reject(new Error('no such directory: ' + path));
    return Promise.resolve(listing(path, entries));
  });
  return { calls, listFiles };
}

/** 一行的层级：组件把缩进交给 CSS 变量 --mft-depth，jsdom 读得到。 */
function depthOf(node: Element | null): string {
  if (!(node instanceof HTMLElement)) throw new Error('missing row');
  return node.style.getPropertyValue('--mft-depth');
}

function rows(container: HTMLElement, selector = '.mft-row'): Element[] {
  return Array.from(container.querySelectorAll(selector));
}

function clickDir(container: HTMLElement, path: string): void {
  const row = container.querySelector('.mft-row.is-dir[data-path="' + path + '"]');
  if (!(row instanceof HTMLElement)) throw new Error('missing directory row: ' + path);
  interact(() => row.click());
}

describe('MorrowFileTree', () => {
  it('renders the workspace root and reads only that one layer', async () => {
    const { calls, listFiles } = treeOf({
      '': [
        { name: 'src', kind: 'dir' },
        { name: 'README.md', kind: 'file', size: 42 },
      ],
    });
    const view = mount(<MorrowFileTree sessionId={SESSION} listFiles={listFiles} />);
    await waitFor(() => rows(view.container).length === 2);

    // 只请求了根目录：子目录的内容在没有被点开之前不存在。
    expect(calls).toEqual(['']);
    const text = view.container.textContent ?? '';
    expect(text).toContain('src/');
    expect(text).toContain('README.md');
    expect(text).toContain('42 B');
    // 目录行可展开、文件行不可展开。
    expect(view.container.querySelector('[data-path="src"]')?.getAttribute('aria-expanded')).toBe(
      'false',
    );
    view.unmount();
  });

  it('requests a subdirectory only when it is opened, and indents what it returns', async () => {
    const { calls, listFiles } = treeOf({
      '': [
        { name: 'src', kind: 'dir' },
        { name: 'docs', kind: 'dir' },
      ],
      src: [{ name: 'main.ts', kind: 'file', size: 10 }],
    });
    const view = mount(<MorrowFileTree sessionId={SESSION} listFiles={listFiles} />);
    await waitFor(() => rows(view.container).length === 2);
    expect(calls).toEqual(['']);

    clickDir(view.container, 'src');
    await waitFor(() => view.container.querySelector('[data-path="src/main.ts"]') !== null);

    // 只多读了 src 这一层：docs 没有被碰。
    expect(calls).toEqual(['', 'src']);
    expect(view.container.querySelector('[data-path="docs"]')).not.toBeNull();

    // 缩进真的变深了：根目录的行在第 0 层，子项在第 1 层。
    expect(depthOf(view.container.querySelector('[data-path="src"]'))).toBe('0');
    expect(depthOf(view.container.querySelector('[data-path="src/main.ts"]'))).toBe('1');

    // 收起不丢已读到的内容，再展开也不重新请求。
    clickDir(view.container, 'src');
    expect(view.container.querySelector('[data-path="src/main.ts"]')).toBeNull();
    clickDir(view.container, 'src');
    await waitFor(() => view.container.querySelector('[data-path="src/main.ts"]') !== null);
    expect(calls).toEqual(['', 'src']);
    view.unmount();
  });

  it('reports a failed subdirectory on that node only', async () => {
    const { listFiles } = treeOf({
      '': [
        { name: 'bad', kind: 'dir' },
        { name: 'good', kind: 'dir' },
        { name: 'keep.md', kind: 'file' },
      ],
      good: [{ name: 'ok.md', kind: 'file' }],
    });
    const view = mount(<MorrowFileTree sessionId={SESSION} listFiles={listFiles} />);
    await waitFor(() => rows(view.container).length === 3);

    clickDir(view.container, 'bad');
    await waitFor(() => (view.container.textContent ?? '').includes('读不到这个目录'));

    // 错只挂在这一行上：另外两行还在，根目录也没有被清空成一句「读不到工作区」。
    expect(view.container.querySelector('[data-path="bad"]')?.className).toContain('is-failed');
    expect(view.container.querySelector('[data-path="good"]')).not.toBeNull();
    expect(view.container.querySelector('[data-path="keep.md"]')).not.toBeNull();
    expect(view.container.querySelector('.mft-root-note')).toBeNull();

    // 邻居照样能展开：一次失败没有把整棵树变成只读。
    clickDir(view.container, 'good');
    await waitFor(() => view.container.querySelector('[data-path="good/ok.md"]') !== null);
    expect(view.container.textContent ?? '').not.toContain('读不到这个工作区的文件清单');
    view.unmount();
  });

  it('stops at the depth limit and says so instead of requesting more', async () => {
    // 一条五层深的链：d0 → d1 → d2 → d3 → d4，每层只有一个目录。
    const dirs: Record<string, FileEntry[]> = {};
    for (let level = 0; level <= MAX_DEPTH; level += 1) {
      const path = level === 0 ? '' : Array.from({ length: level }, (_, i) => 'd' + i).join('/');
      dirs[path] = [{ name: 'd' + level, kind: 'dir' }];
    }
    const { calls, listFiles } = treeOf(dirs);
    const view = mount(<MorrowFileTree sessionId={SESSION} listFiles={listFiles} />);
    await waitFor(() => rows(view.container).length === 1);

    for (let level = 0; level < MAX_DEPTH; level += 1) {
      const path = Array.from({ length: level }, (_, i) => 'd' + i).join('/');
      const next = path === '' ? 'd0' : path + '/d' + level;
      clickDir(view.container, next);
      await waitFor(() => view.container.querySelector('[data-path="' + next + '"]') !== null);
    }

    // 到顶的那一层：点开只给一句说明，且不再发请求。
    const deepest = Array.from({ length: MAX_DEPTH }, (_, i) => 'd' + i).join('/');
    const deepestChild = deepest + '/d' + MAX_DEPTH;
    expect(calls).toEqual(['', 'd0', 'd0/d1', 'd0/d1/d2', deepest]);

    const before = calls.length;
    clickDir(view.container, deepestChild);
    await waitFor(() => (view.container.textContent ?? '').includes('层级太深，不再展开'));

    // 收起再展开一次，仍然一个请求都不发：到顶就是到顶。
    clickDir(view.container, deepestChild);
    clickDir(view.container, deepestChild);
    expect(calls.length).toBe(before);
    expect(view.container.textContent ?? '').toContain('层级太深，不再展开');

    // 最深那一行确实在第 MAX_DEPTH 层，缩进不是靠猜的。
    expect(depthOf(view.container.querySelector('[data-path="' + deepest + '"]'))).toBe(
      String(MAX_DEPTH - 1),
    );
    expect(depthOf(view.container.querySelector('[data-path="' + deepestChild + '"]'))).toBe(
      String(MAX_DEPTH),
    );
    view.unmount();
  });

  it('offers no way to open a file, because the preview shell cannot read one', async () => {
    const { listFiles } = treeOf({
      '': [
        { name: 'src', kind: 'dir' },
        { name: 'README.md', kind: 'file', size: 7 },
      ],
    });
    const view = mount(<MorrowFileTree sessionId={SESSION} listFiles={listFiles} />);
    await waitFor(() => rows(view.container).length === 2);

    // 文件行是 <div>，不是按钮也没有 onClick：点了没反应的行比没有这一行更糟。
    const file = view.container.querySelector('[data-path="README.md"]');
    expect(file?.tagName).toBe('DIV');
    expect(file?.querySelector('button')).toBeNull();
    // 树里唯一的按钮是可展开的目录行。
    for (const button of Array.from(view.container.querySelectorAll('button'))) {
      expect(button.className).toContain('is-dir');
    }
    // 相对路径写在 title 上：文件名下面不用再挤一行。
    expect(file?.getAttribute('title')).toBe('README.md');
    view.unmount();
  });

  it('says one sentence when the root itself cannot be read', async () => {
    const listFiles = vi.fn(() => Promise.reject(new Error('workspace is not a directory')));
    const view = mount(<MorrowFileTree sessionId={SESSION} listFiles={listFiles} />);
    await waitFor(() => view.container.querySelector('.mft-root-note') !== null);

    expect(view.container.textContent ?? '').toContain('workspace is not a directory');
    // 读不到就写一句话，绝不画一棵假树。
    expect(rows(view.container)).toHaveLength(0);
    view.unmount();
  });
});
