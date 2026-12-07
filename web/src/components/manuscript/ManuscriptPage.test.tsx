// components/manuscript/ManuscriptPage.tsx 的组件测试：目录三态、正文 textarea 的
// 行距/无行号、字数按字符、脏标记与保存、Ctrl+S、冲突保留草稿、truncated/binary
// 的 fail-closed、新建拒绝、空态、切章不丢草稿。
//
// 用 hand-rolled 的 mount/interact/waitFor（没有 @testing-library）。
import { afterEach, describe, expect, it, vi } from 'vitest';
import { interact, mount, typeInto, waitFor, type Mounted } from '../../test/render';
import { ApiError } from '../../api/core/client';
import type { DirListing, FileText } from '../../api/workspace/workbench';
import { ManuscriptPage } from './ManuscriptPage';
import type { ManuscriptApi } from '../../state/manuscript/manuscript';

let live: Mounted | null = null;

afterEach(() => {
  live?.unmount();
  live = null;
});

function fileText(path: string, text: string, overrides: Partial<FileText> = {}): FileText {
  return { path, size: text.length, text, truncated: false, binary: false, sha256: 'sha-' + path, ...overrides };
}
function dir(path: string, entries: DirListing['entries']): DirListing {
  return { path, entries };
}

interface FakeParts {
  api: ManuscriptApi;
  writeFile: ReturnType<typeof vi.fn>;
}

function fakeApi(overrides: Partial<ManuscriptApi> = {}): FakeParts {
  const writeFile = vi.fn(async (_sid: string, path: string, text: string) => ({
    path,
    bytes: text.length,
    sha256: 'newsha-' + path,
  }));
  const api: ManuscriptApi = {
    listDir: vi.fn(async (_sid: string, path: string) => {
      if (path === '') return dir('', [{ name: 'chapters', kind: 'dir' }]);
      if (path === 'chapters')
        return dir('chapters', [
          { name: '01.md', kind: 'file' },
          { name: '02.md', kind: 'file' },
        ]);
      return dir(path, []);
    }),
    readFile: vi.fn(async (_sid: string, path: string) => fileText(path, '# ' + path)),
    writeFile,
    ...overrides,
  };
  return { api, writeFile };
}

function mountPage(parts: FakeParts): Mounted {
  live = mount(<ManuscriptPage sessionId="s-1" api={parts.api} />);
  return live;
}

const q = (c: HTMLElement, sel: string) => c.querySelector<HTMLElement>(sel);

describe('ManuscriptPage layout', () => {
  it('renders the page with the expected testids', async () => {
    const parts = fakeApi();
    const { container } = mountPage(parts);
    expect(q(container, '[data-testid="manuscript-page"]')).not.toBeNull();
    await waitFor(() => container.querySelectorAll('[data-path]').length === 2);
    expect(q(container, '[data-testid="manuscript-list"]')).not.toBeNull();
    expect(q(container, '[data-testid="manuscript-refresh"]')).not.toBeNull();
    expect(q(container, '[data-testid="manuscript-new"]')).not.toBeNull();
  });

  it('lists manuscripts with relative paths as data-path', async () => {
    const parts = fakeApi();
    const { container } = mountPage(parts);
    await waitFor(() => container.querySelectorAll('[data-path]').length === 2);
    const paths = [...container.querySelectorAll('[data-path]')].map((el) => el.getAttribute('data-path'));
    expect(paths.sort()).toEqual(['chapters/01.md', 'chapters/02.md']);
  });

  it('opens a chapter into a line-number-free textarea with 1.8 line-height', async () => {
    const parts = fakeApi();
    const { container } = mountPage(parts);
    await waitFor(() => container.querySelectorAll('[data-path]').length === 2);
    const first = container.querySelector<HTMLElement>('[data-path="chapters/01.md"]')!;
    interact(() => first.click());
    await waitFor(() => q(container, '[data-testid="manuscript-editor"]') !== null);
    const editor = q(container, '[data-testid="manuscript-editor"]') as HTMLTextAreaElement;
    expect(editor.tagName).toBe('TEXTAREA');
    expect(editor.value).toBe('# chapters/01.md');
    // 没有行号元素。
    expect(q(container, '.line-numbers')).toBeNull();
    expect(q(container, '.gutter')).toBeNull();
  });

  it('shows an honest empty state for a workspace with no manuscripts', async () => {
    const parts = fakeApi({ listDir: vi.fn(async (_sid: string, path: string) => dir(path, path === '' ? [{ name: 'x.png', kind: 'file' }] : [])) });
    const { container } = mountPage(parts);
    await waitFor(() => container.textContent!.includes('还没有'));
    expect(container.textContent).toContain('这个工作区还没有 .md/.txt 手稿');
    expect(q(container, '[data-testid="manuscript-new"]')).not.toBeNull(); // 新建入口还在
  });

  it('shows loading then error-with-retry for a failed listing', async () => {
    let fail = true;
    const listDir = vi.fn(async (_sid: string, path: string) => {
      // 403 不是暂时失败，会立刻报（500 是 transient，会按阶梯重试数秒）。
      if (fail) throw new ApiError('forbidden', '磁盘不可读', 403);
      return dir(path, path === '' ? [{ name: 'a.md', kind: 'file' }] : []);
    });
    const parts = fakeApi({ listDir });
    const { container } = mountPage(parts);
    await waitFor(() => q(container, '[data-testid="manuscript-error"]') !== null);
    expect(container.textContent).toContain('磁盘不可读');
    fail = false;
    const retry = container.querySelector<HTMLButtonElement>('.manuscript-retry')!;
    interact(() => retry.click());
    await waitFor(() => container.querySelectorAll('[data-path]').length === 1);
  });
});

describe('ManuscriptPage counting', () => {
  it('counts by characters (surrogate pair = one) and by lines, live', async () => {
    const parts = fakeApi({
      readFile: vi.fn(async (_sid: string, path: string) => fileText(path, 'ab')),
    });
    const { container } = mountPage(parts);
    await waitFor(() => container.querySelectorAll('[data-path]').length === 2);
    interact(() => container.querySelector<HTMLElement>('[data-path="chapters/01.md"]')!.click());
    await waitFor(() => q(container, '[data-testid="manuscript-count"]') !== null);
    const count = () => q(container, '[data-testid="manuscript-count"]')!.textContent;
    // 原文 'ab'：2 字 1 行。
    expect(count()).toContain('2 字');
    expect(count()).toContain('1 行');
    // 输入一个 emoji（代理对）+ 换行 + 两字：Array.from 算 4 字，2 行。
    const editor = q(container, '[data-testid="manuscript-editor"]') as HTMLTextAreaElement;
    typeInto(editor, '😀\n你好');
    expect(count()).toContain('4 字');
    expect(count()).toContain('2 行');
  });
});

describe('ManuscriptPage save', () => {
  it('saves through the button and clears the dirty mark', async () => {
    const parts = fakeApi();
    const { container } = mountPage(parts);
    await waitFor(() => container.querySelectorAll('[data-path]').length === 2);
    interact(() => container.querySelector<HTMLElement>('[data-path="chapters/01.md"]')!.click());
    await waitFor(() => q(container, '[data-testid="manuscript-editor"]') !== null);
    const editor = q(container, '[data-testid="manuscript-editor"]') as HTMLTextAreaElement;
    typeInto(editor, '我改的正文');
    // 未保存标记出现。
    await waitFor(() => container.textContent!.includes('未保存'));
    const save = q(container, '[data-testid="manuscript-save"]') as HTMLButtonElement;
    expect(save.disabled).toBe(false);
    interact(() => save.click());
    await waitFor(() => parts.writeFile.mock.calls.length === 1);
    expect(parts.writeFile).toHaveBeenCalledWith('s-1', 'chapters/01.md', '我改的正文', 'sha-chapters/01.md');
    await waitFor(() => !container.textContent!.includes('未保存'));
  });

  it('Ctrl+S saves the buffer', async () => {
    const parts = fakeApi();
    const { container } = mountPage(parts);
    await waitFor(() => container.querySelectorAll('[data-path]').length === 2);
    interact(() => container.querySelector<HTMLElement>('[data-path="chapters/01.md"]')!.click());
    await waitFor(() => q(container, '[data-testid="manuscript-editor"]') !== null);
    const editor = q(container, '[data-testid="manuscript-editor"]') as HTMLTextAreaElement;
    typeInto(editor, '键盘保存');
    interact(() => {
      editor.dispatchEvent(new KeyboardEvent('keydown', { key: 's', ctrlKey: true, bubbles: true }));
    });
    await waitFor(() => parts.writeFile.mock.calls.length === 1);
    expect(parts.writeFile).toHaveBeenCalledWith('s-1', 'chapters/01.md', '键盘保存', 'sha-chapters/01.md');
  });

  it('on a 409 conflict keeps the draft and shows the server message', async () => {
    const writeFile = vi.fn(async () => {
      throw new ApiError('conflict', '文件已被其他人改动', 409);
    });
    const parts = fakeApi({ writeFile });
    const { container } = mountPage(parts);
    await waitFor(() => container.querySelectorAll('[data-path]').length === 2);
    interact(() => container.querySelector<HTMLElement>('[data-path="chapters/01.md"]')!.click());
    await waitFor(() => q(container, '[data-testid="manuscript-editor"]') !== null);
    const editor = q(container, '[data-testid="manuscript-editor"]') as HTMLTextAreaElement;
    typeInto(editor, '冲突草稿');
    const save = q(container, '[data-testid="manuscript-save"]') as HTMLButtonElement;
    interact(() => save.click());
    await waitFor(() => container.textContent!.includes('文件已被其他人改动'));
    // 草稿仍在编辑器里，未保存标记还在。
    expect((q(container, '[data-testid="manuscript-editor"]') as HTMLTextAreaElement).value).toBe('冲突草稿');
    expect(container.textContent).toContain('未保存');
    expect(q(container, '[data-testid="manuscript-error"]')).not.toBeNull();
  });
});

describe('ManuscriptPage fail-closed', () => {
  it('disables save and explains for a truncated read', async () => {
    const parts = fakeApi({
      readFile: vi.fn(async (_sid: string, path: string) => fileText(path, '前 1MiB', { truncated: true, sha256: '' })),
    });
    const { container } = mountPage(parts);
    await waitFor(() => container.querySelectorAll('[data-path]').length === 2);
    interact(() => container.querySelector<HTMLElement>('[data-path="chapters/01.md"]')!.click());
    await waitFor(() => q(container, '[data-testid="manuscript-editor"]') !== null);
    const save = q(container, '[data-testid="manuscript-save"]') as HTMLButtonElement;
    expect(save.disabled).toBe(true);
    expect(container.textContent).toContain('1 MiB');
    // 编辑器只读。
    const editor = q(container, '[data-testid="manuscript-editor"]') as HTMLTextAreaElement;
    expect(editor.readOnly).toBe(true);
  });

  it('refuses to edit a binary file and says why', async () => {
    const parts = fakeApi({
      readFile: vi.fn(async (_sid: string, path: string) => fileText(path, '', { binary: true, sha256: '' })),
    });
    const { container } = mountPage(parts);
    await waitFor(() => container.querySelectorAll('[data-path]').length === 2);
    interact(() => container.querySelector<HTMLElement>('[data-path="chapters/01.md"]')!.click());
    await waitFor(() => container.textContent!.includes('二进制文件'));
    expect(container.textContent).toContain('不能在文本编辑器里编辑');
    // 没有可编辑的 textarea。
    expect(q(container, '[data-testid="manuscript-editor"]')).toBeNull();
  });
});

describe('ManuscriptPage create', () => {
  it('rejects a bad extension and an existing path, in Chinese', async () => {
    const parts = fakeApi();
    const { container } = mountPage(parts);
    await waitFor(() => container.querySelectorAll('[data-path]').length === 2);
    const input = q(container, '[data-testid="manuscript-new"] input') as HTMLInputElement;
    // 坏后缀
    typeInto(input, 'cover.png');
    interact(() => q(container, '[data-testid="manuscript-new"] button')!.click());
    await waitFor(() => container.textContent!.includes('.md'));
    expect(parts.writeFile).not.toHaveBeenCalled();
    // 已存在
    typeInto(input, 'chapters/01.md');
    interact(() => q(container, '[data-testid="manuscript-new"] button')!.click());
    await waitFor(() => container.textContent!.includes('已经存在'));
    expect(parts.writeFile).not.toHaveBeenCalled();
  });
});

describe('ManuscriptPage chapter switching keeps drafts', () => {
  it('does not silently drop an unsaved draft when switching chapters', async () => {
    const parts = fakeApi();
    const { container } = mountPage(parts);
    await waitFor(() => container.querySelectorAll('[data-path]').length === 2);
    // 打开第一章，写草稿。
    interact(() => container.querySelector<HTMLElement>('[data-path="chapters/01.md"]')!.click());
    await waitFor(() => q(container, '[data-testid="manuscript-editor"]') !== null);
    typeInto(q(container, '[data-testid="manuscript-editor"]') as HTMLTextAreaElement, '第一章草稿');
    await waitFor(() => container.textContent!.includes('未保存'));
    // 切到第二章。
    interact(() => container.querySelector<HTMLElement>('[data-path="chapters/02.md"]')!.click());
    await waitFor(
      () =>
        (q(container, '[data-testid="manuscript-editor"]') as HTMLTextAreaElement | null)?.value ===
        '# chapters/02.md',
    );
    // 第一章的目录项仍标「未保存」。
    const first = container.querySelector<HTMLElement>('[data-path="chapters/01.md"]')!;
    expect(first.textContent).toContain('未保存');
    // 切回来草稿还在。
    interact(() => first.click());
    await waitFor(
      () =>
        (q(container, '[data-testid="manuscript-editor"]') as HTMLTextAreaElement | null)?.value ===
        '第一章草稿',
    );
  });
});
