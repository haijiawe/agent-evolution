// state/manuscript/manuscript.ts 的单元测试：目录递归的深度/条目上限、字数与三态、
// 保存与冲突、truncated/binary 的 fail-closed、新建、切章不丢草稿、重试阶梯。
//
// 用假 ManuscriptApi，不起服务器。重试的 wait 注入成立即返回，别真等两秒。
import { describe, expect, it, vi } from 'vitest';
import { ApiError } from '../../api/core/client';
import {
  ManuscriptStore,
  isManuscriptPath,
  MAX_DEPTH,
  MAX_ENTRIES,
  type ManuscriptApi,
} from './manuscript';
import type { DirListing, FileText } from '../../api/workspace/workbench';

function fileText(path: string, text: string, overrides: Partial<FileText> = {}): FileText {
  return {
    path,
    size: text.length,
    text,
    truncated: false,
    binary: false,
    sha256: 'sha-' + path,
    ...overrides,
  };
}

function dir(path: string, entries: DirListing['entries']): DirListing {
  return { path, entries };
}

/** 一棵最小的假树 + 可控的读/写。 */
function fakeApi(overrides: Partial<ManuscriptApi> = {}): ManuscriptApi {
  return {
    listDir: vi.fn(async (_sid: string, path: string) => {
      if (path === '') {
        return dir('', [
          { name: 'chapters', kind: 'dir' },
          { name: 'outline.md', kind: 'file' },
        ]);
      }
      if (path === 'chapters') {
        return dir('chapters', [
          { name: '01.md', kind: 'file' },
          { name: '02.markdown', kind: 'file' },
          { name: 'notes.txt', kind: 'file' },
          { name: 'cover.png', kind: 'file' },
        ]);
      }
      return dir(path, []);
    }),
    readFile: vi.fn(async (_sid: string, path: string) => fileText(path, '# ' + path)),
    writeFile: vi.fn(async (_sid: string, path: string, text: string) => ({
      path,
      bytes: text.length,
      sha256: 'sha2-' + path,
    })),
    ...overrides,
  };
}

function makeStore(api: ManuscriptApi, retry?: { delaysMs?: readonly number[]; wait?: (ms: number) => Promise<void> }) {
  return new ManuscriptStore({ sessionId: 's-1', api, retry });
}

describe('isManuscriptPath', () => {
  it('accepts the three extensions case-insensitively and rejects the rest', () => {
    expect(isManuscriptPath('a.md')).toBe(true);
    expect(isManuscriptPath('dir/b.MARKDOWN')).toBe(true);
    expect(isManuscriptPath('c.txt')).toBe(true);
    expect(isManuscriptPath('cover.png')).toBe(false);
    expect(isManuscriptPath('noext')).toBe(false);
  });
});

describe('ManuscriptStore directory', () => {
  it('collects .md/.markdown/.txt recursively and shows relative paths', async () => {
    const api = fakeApi();
    const store = makeStore(api);
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().tree).not.toBeNull());
    const tree = store.getSnapshot().tree!;
    expect(tree.files.map((f) => f.path).sort()).toEqual(
      ['chapters/01.md', 'chapters/02.markdown', 'chapters/notes.txt', 'outline.md'].sort(),
    );
    expect(tree.truncated).toBe(false);
  });

  it('keeps an honest empty state when the workspace has no manuscripts', async () => {
    const api = fakeApi({
      listDir: vi.fn(async (_sid: string, path: string) => dir(path, [{ name: 'cover.png', kind: 'file' }])),
    });
    const store = makeStore(api);
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().tree).not.toBeNull());
    expect(store.getSnapshot().tree!.files).toEqual([]);
  });

  it('stops at MAX_ENTRIES and reports truncated', async () => {
    // 一个目录里塞满手稿，超过条目上限。
    const many = Array.from({ length: MAX_ENTRIES + 50 }, (_, i) => ({
      name: `f${String(i).padStart(4, '0')}.md`,
      kind: 'file' as const,
    }));
    const api = fakeApi({
      listDir: vi.fn(async (_sid: string, path: string) => dir(path, path === '' ? many : [])),
    });
    const store = makeStore(api);
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().tree).not.toBeNull());
    const tree = store.getSnapshot().tree!;
    expect(tree.truncated).toBe(true);
    expect(tree.files.length).toBe(MAX_ENTRIES);
  });

  it('does not descend past MAX_DEPTH', async () => {
    // 每层只有一个子目录，直到一个很深的层才放一个文件；深度上限之外的不该出现。
    const deep = (depth: number): DirListing => dir('', [
      { name: 'd' + String(depth), kind: 'dir' },
      ...(depth > MAX_DEPTH ? [{ name: `too-deep${String(depth)}.md`, kind: 'file' as const }] : []),
    ]);
    let calls = 0;
    const api = fakeApi({
      listDir: vi.fn(async (_sid: string, path: string) => {
        calls += 1;
        if (path === '') return dir('', [{ name: 'd0', kind: 'dir' }]);
        const depth = path.split('/').length;
        return deep(depth);
      }),
    });
    const store = makeStore(api);
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().tree).not.toBeNull());
    const tree = store.getSnapshot().tree!;
    // 路径层数（'/' 数 + 1）永远不超过 MAX_DEPTH。
    for (const file of tree.files) {
      expect(file.path.split('/').length).toBeLessThanOrEqual(MAX_DEPTH + 1);
    }
    expect(calls).toBeGreaterThan(0);
  });

  it('surfaces a root read failure as a message (not an empty state)', async () => {
    const api = fakeApi({
      listDir: vi.fn(async () => {
        throw new ApiError('forbidden', '只读会话', 403);
      }),
    });
    const store = makeStore(api, { delaysMs: [], wait: async () => undefined });
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().treeLoading).toBe(false));
    expect(store.getSnapshot().tree).toBeNull();
    expect(store.getSnapshot().treeError).toContain('forbidden');
  });
});

describe('ManuscriptStore open/edit/save', () => {
  it('opens a chapter and adopts the read bytes as the clean baseline', async () => {
    const api = fakeApi();
    const store = makeStore(api);
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().tree).not.toBeNull());
    store.open('chapters/01.md');
    await vi.waitFor(() => expect(store.getSnapshot().doc?.file).not.toBeNull());
    const doc = store.getSnapshot().doc!;
    expect(doc.file!.text).toBe('# chapters/01.md');
    expect(store.getSnapshot().drafts['chapters/01.md']).toBeUndefined();
  });

  it('marks dirty on edit and clears it when the text returns to the read bytes', async () => {
    const api = fakeApi();
    const store = makeStore(api);
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().tree).not.toBeNull());
    store.open('chapters/01.md');
    await vi.waitFor(() => expect(store.getSnapshot().doc?.file).not.toBeNull());
    store.edit('变成草稿');
    expect(store.getSnapshot().drafts['chapters/01.md']).toBe('变成草稿');
    store.edit('# chapters/01.md');
    expect(store.getSnapshot().drafts['chapters/01.md']).toBeUndefined();
  });

  it('saves with the read sha256 as the expected token and adopts the answer', async () => {
    const writeFile = vi.fn(async (_sid: string, path: string, text: string) => ({
      path,
      bytes: text.length,
      sha256: 'sha9-' + path,
    }));
    const api = fakeApi({ writeFile });
    const store = makeStore(api);
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().tree).not.toBeNull());
    store.open('chapters/01.md');
    await vi.waitFor(() => expect(store.getSnapshot().doc?.file).not.toBeNull());
    store.edit('新正文');
    await store.save();
    expect(writeFile).toHaveBeenCalledWith('s-1', 'chapters/01.md', '新正文', 'sha-chapters/01.md');
    const doc = store.getSnapshot().doc!;
    expect(doc.file!.sha256).toBe('sha9-chapters/01.md');
    expect(doc.file!.text).toBe('新正文');
    expect(store.getSnapshot().drafts['chapters/01.md']).toBeUndefined();
  });

  it('passes undefined (not "") when the read had no sha256 token', async () => {
    const writeFile = vi.fn(async (_sid: string, path: string, text: string) => ({
      path,
      bytes: text.length,
      sha256: 'x',
    }));
    const api = fakeApi({
      writeFile,
      readFile: vi.fn(async (_sid: string, path: string) => fileText(path, 'text', { sha256: '' })),
    });
    const store = makeStore(api);
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().tree).not.toBeNull());
    store.open('chapters/01.md');
    await vi.waitFor(() => expect(store.getSnapshot().doc?.file).not.toBeNull());
    store.edit('改');
    await store.save();
    expect(writeFile).toHaveBeenCalledWith('s-1', 'chapters/01.md', '改', undefined);
  });

  it('on conflict keeps the draft and shows the server message, never overwrites', async () => {
    const writeFile = vi.fn(async () => {
      throw new ApiError('conflict', '文件已被其他人改动', 409);
    });
    const api = fakeApi({ writeFile });
    const store = makeStore(api);
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().tree).not.toBeNull());
    store.open('chapters/01.md');
    await vi.waitFor(() => expect(store.getSnapshot().doc?.file).not.toBeNull());
    store.edit('我写的东西');
    await store.save();
    const snap = store.getSnapshot();
    expect(snap.drafts['chapters/01.md']).toBe('我写的东西'); // 草稿还在
    expect(snap.saveError).toContain('conflict');
    expect(snap.saveError).toContain('文件已被其他人改动'); // 服务器原话
    expect(snap.saving).toBe(false);
  });

  it('refuses to save a truncated read (fail closed)', async () => {
    const writeFile = vi.fn(async (_sid: string, p: string, text: string) => ({ path: p, bytes: text.length, sha256: 'x' }));
    const api = fakeApi({
      writeFile,
      readFile: vi.fn(async (_sid: string, path: string) =>
        fileText(path, '前 1MiB', { truncated: true, sha256: '' }),
      ),
    });
    const store = makeStore(api);
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().tree).not.toBeNull());
    store.open('chapters/01.md');
    await vi.waitFor(() => expect(store.getSnapshot().doc?.file).not.toBeNull());
    store.edit('想覆盖');
    await store.save();
    expect(writeFile).not.toHaveBeenCalled();
    expect(store.getSnapshot().saveError).toContain('1 MiB');
    expect(store.getSnapshot().drafts['chapters/01.md']).toBe('想覆盖');
  });

  it('refuses to save a binary file (fail closed)', async () => {
    const writeFile = vi.fn(async (_sid: string, p: string, text: string) => ({ path: p, bytes: text.length, sha256: 'x' }));
    const api = fakeApi({
      writeFile,
      readFile: vi.fn(async (_sid: string, path: string) =>
        fileText(path, '', { binary: true, sha256: '' }),
      ),
    });
    const store = makeStore(api);
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().tree).not.toBeNull());
    store.open('chapters/01.md');
    await vi.waitFor(() => expect(store.getSnapshot().doc?.file).not.toBeNull());
    // binary 的 doc 不允许 edit（file.text 存在但视图会禁用）；直接调 save 也拒绝。
    await store.save();
    expect(writeFile).not.toHaveBeenCalled();
  });
});

describe('ManuscriptStore drafts survive chapter switches', () => {
  it('keeps an unsaved draft when switching away and back', async () => {
    const api = fakeApi();
    const store = makeStore(api);
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().tree).not.toBeNull());
    store.open('chapters/01.md');
    await vi.waitFor(() => expect(store.getSnapshot().doc?.file).not.toBeNull());
    store.edit('第一章的草稿');
    // 切到另一章
    store.open('chapters/02.markdown');
    await vi.waitFor(() => expect(store.getSnapshot().doc?.path).toBe('chapters/02.markdown'));
    expect(store.getSnapshot().drafts['chapters/01.md']).toBe('第一章的草稿'); // 没丢
    // 切回来还在
    store.open('chapters/01.md');
    await vi.waitFor(() => expect(store.getSnapshot().doc?.path).toBe('chapters/01.md'));
    expect(store.getSnapshot().drafts['chapters/01.md']).toBe('第一章的草稿');
  });
});

describe('ManuscriptStore create', () => {
  it('rejects a non-manuscript extension', async () => {
    const api = fakeApi();
    const store = makeStore(api);
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().tree).not.toBeNull());
    store.setNewPath('cover.png');
    await store.create();
    expect(store.getSnapshot().newError).toContain('.md');
    expect(api.writeFile).not.toHaveBeenCalled();
  });

  it('refuses to create a path that already exists (no overwrite)', async () => {
    const api = fakeApi();
    const store = makeStore(api);
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().tree).not.toBeNull());
    store.setNewPath('chapters/01.md');
    await store.create();
    expect(store.getSnapshot().newError).toContain('已经存在');
    expect(api.writeFile).not.toHaveBeenCalled();
  });

  it('explains a missing directory instead of repeating not_found', async () => {
    // 服务器的 write_file 有意不替新文件造目录。它回的是 not_found——准确，但对着
    // 一个刚打错路径的人，这句话等于没说。这里钉住「换成能照着做的话」。
    const api = fakeApi({
      writeFile: vi.fn(async () => {
        throw new ApiError('not_found', 'no such file or directory', 404);
      }),
    });
    const store = makeStore(api);
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().tree).not.toBeNull());
    store.setNewPath('chapters/没有这个目录/第一章.md');
    await store.create();
    const message = store.getSnapshot().newError ?? '';
    expect(message).toContain('目标目录不存在');
    expect(message).toContain('chapters/没有这个目录/');
    expect(message).toContain('not_found');
    expect(store.getSnapshot().doc).toBeNull();
  });

  it('creates a new manuscript and opens it', async () => {
    const writeFile = vi.fn(async (_sid: string, path: string, text: string, token?: string) => {
      void token;
      return { path, bytes: text.length, sha256: 's' };
    });
    // 新建前根目录是空的；writeFile 之后 listDir 才把它列出来 —— 这样 start 那一次
    // 收集不会让 new.md 提前「已存在」，也验证了新建后确实刷新了目录。
    let created = false;
    const api = fakeApi({
      writeFile: vi.fn(async (_sid: string, path: string, text: string, token?: string) => {
        created = true;
        return writeFile(_sid, path, text, token);
      }),
      listDir: vi.fn(async (_sid: string, path: string) => {
        if (path === '') return dir('', created ? [{ name: 'new.md', kind: 'file' }] : []);
        return dir(path, []);
      }),
      readFile: vi.fn(async (_sid: string, path: string) => fileText(path, '')),
    });
    const store = makeStore(api);
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().tree).not.toBeNull());
    store.setNewPath('new.md');
    await store.create();
    expect(writeFile).toHaveBeenCalledWith('s-1', 'new.md', '', undefined);
    await vi.waitFor(() => expect(store.getSnapshot().doc?.path).toBe('new.md'));
    expect(store.getSnapshot().newPath).toBe('');
  });
});

describe('ManuscriptStore retry ladder', () => {
  it('retries a transient failure with the injected ladder and then succeeds', async () => {
    let attempts = 0;
    const waits: number[] = [];
    const api = fakeApi({
      readFile: vi.fn(async (_sid: string, path: string) => {
        attempts += 1;
        if (attempts < 3) throw new TypeError('Failed to fetch');
        return fileText(path, 'ok');
      }),
    });
    const store = makeStore(api, {
      delaysMs: [400, 1200, 3000],
      wait: async (ms: number) => {
        waits.push(ms);
      },
    });
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().tree).not.toBeNull());
    store.open('chapters/01.md');
    await vi.waitFor(() => expect(store.getSnapshot().doc?.file).not.toBeNull());
    expect(attempts).toBe(3);
    expect(waits).toEqual([400, 1200]);
  });

  it('does not retry a 404 (not transient) — reports at once', async () => {
    let attempts = 0;
    const api = fakeApi({
      readFile: vi.fn(async () => {
        attempts += 1;
        throw new ApiError('not_found', '没有这个文件', 404);
      }),
    });
    const store = makeStore(api, { delaysMs: [400, 1200, 3000], wait: async () => undefined });
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().tree).not.toBeNull());
    store.open('chapters/01.md');
    await vi.waitFor(() => expect(store.getSnapshot().doc?.error).not.toBeNull());
    expect(attempts).toBe(1);
    expect(store.getSnapshot().doc!.error).toContain('not_found');
  });
});
