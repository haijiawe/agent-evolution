import { describe, expect, it, vi } from 'vitest';
import { Presents, workspaceRelativePath } from './Presents';
import { interact, mount, waitFor } from '../../test/render';

async function renderLoad(load: () => Promise<unknown>, onOpen?: (path: string) => boolean) {
  const view = mount(<Presents load={load} onOpen={onOpen} />);
  await waitFor(() => !(view.container.textContent ?? '').includes('正在读取清单…'));
  return view;
}

const ROWS = {
  presents: [
    {
      ts: Date.UTC(2026, 10, 20, 9, 41, 1),
      path: 'D:\\out\\report.csv',
      size: 2048,
      description: 'the numbers you asked for',
    },
    {
      ts: 0,
      path: 'D:\\out\\older.md',
      size: 12,
      description: '',
    },
  ],
  skipped: 1,
  truncated: false,
  note: null,
};

describe('Presents', () => {
  it('lists handoffs in the order the server sent them', async () => {
    const view = await renderLoad(() => Promise.resolve(ROWS));
    const text = view.container.textContent ?? '';
    expect(text).toContain('report.csv');
    expect(text).toContain('2.0 KB');
    expect(text).toContain('the numbers you asked for');
    // Second row: no description, no recorded time.
    expect(text).toContain('older.md');
    expect(text).toContain('时间未记录');
    const names = [...view.container.querySelectorAll('.present-name')].map(
      (node) => node.textContent,
    );
    // Newest first is the server's order and the pane's job is to keep it.
    expect(names).toEqual(['report.csv', 'older.md']);
    view.unmount();
  });

  it('shows the whole path as selectable text, never as a link', async () => {
    const view = await renderLoad(() => Promise.resolve(ROWS));
    const path = view.container.querySelector('.present-path');
    expect(path?.textContent).toBe('D:\\out\\report.csv');
    // A `file:` link is blocked by the browser; an anchor here would be a lie.
    expect(view.container.querySelector('a')).toBeNull();
    view.unmount();
  });

  it('says the list is partial when lines were skipped', async () => {
    const view = await renderLoad(() => Promise.resolve(ROWS));
    const partial = view.container.querySelector('.presents-partial');
    expect(partial?.textContent).toContain('1 行无法读取');
    view.unmount();
  });

  it('opens a remote handoff through the workspace-relative path', async () => {
    const open = vi.fn(() => true);
    const remote = {
      presents: [
        {
          ts: 1,
          path: 'deploy@host:/workspace/reports/q3.md',
          size: 17,
          description: 'remote report',
          remote: { target: 'deploy@host', workspace: '/workspace' },
        },
      ],
      skipped: 0,
      truncated: false,
      note: null,
    };
    const view = await renderLoad(() => Promise.resolve(remote), open);
    const button = view.container.querySelector('.present-open');
    expect(button?.textContent).toBe('打开');
    interact(() => {
      (button as HTMLElement).click();
    });
    expect(open).toHaveBeenCalledWith('reports/q3.md');
    expect(view.container.querySelector('.present-path')).toBeNull();
    view.unmount();
  });

  it('says a click was not taken instead of pretending it opened', async () => {
    const remote = {
      presents: [
        {
          ts: 1,
          path: 'deploy@host:/workspace/reports/q3.md',
          size: 17,
          description: '',
          remote: { target: 'deploy@host', workspace: '/workspace' },
        },
      ],
      skipped: 0,
      truncated: false,
      note: null,
    };
    const view = await renderLoad(() => Promise.resolve(remote), () => false);
    interact(() => {
      (view.container.querySelector('.present-open') as HTMLElement).click();
    });
    expect(view.container.textContent).toContain('右栏工作台没有接收');
    view.unmount();
  });

  it('says the list is cut short when the server truncated it', async () => {
    const view = await renderLoad(() =>
      Promise.resolve({ ...ROWS, skipped: 0, truncated: true, note: 'the manifest was cut' }),
    );
    const partial = view.container.querySelector('.presents-partial');
    expect(partial?.textContent).toContain('列表被截断了');
    expect(partial?.textContent).toContain('清单里还有更多内容');
    view.unmount();
  });

  it('separates "nothing presented" from "could not read"', async () => {
    const empty = await renderLoad(() =>
      Promise.resolve({ presents: [], skipped: 0, truncated: false, note: null }),
    );
    expect(empty.container.querySelector('.presents-empty')).not.toBeNull();
    expect(empty.container.querySelector('.presents-empty-title')?.textContent).toBe('还没有交付');
    expect(empty.container.querySelector('.banner-error')).toBeNull();
    empty.unmount();

    const broken = await renderLoad(() => Promise.reject(new Error('boom')));
    // A failure is its own state: no empty-list sentence, which would read as
    // "nothing was presented" when the truth is "nothing could be read".
    expect(broken.container.querySelector('.presents-empty')).toBeNull();
    const banner = broken.container.querySelector('.banner-error');
    expect(banner?.textContent).toContain('boom');
    expect(banner?.textContent).toContain('这里没有显示任何内容');
    broken.unmount();
  });

  it('re-reads only when asked', async () => {
    let calls = 0;
    const view = await renderLoad(() => {
      calls += 1;
      return Promise.resolve(ROWS);
    });
    expect(calls).toBe(1);
    const retry = view.container.querySelector('.presents-retry');
    expect(retry).not.toBeNull();
    interact(() => {
      (retry as HTMLElement).click();
    });
    await waitFor(() => calls === 2);
    expect(calls).toBe(2);
    view.unmount();
  });
});

describe('workspaceRelativePath', () => {
  it('converts a Windows path without caring about case', () => {
    expect(workspaceRelativePath('C:\\Work\\Repo\\out\\a.md', 'c:/work/repo')).toBe('out/a.md');
  });

  it('keeps POSIX comparison case-sensitive', () => {
    expect(workspaceRelativePath('/srv/repo/out/a.md', '/srv/repo')).toBe('out/a.md');
    expect(workspaceRelativePath('/srv/Repo/out/a.md', '/srv/repo')).toBeNull();
  });

  it('returns null outside the workspace or when the workspace is unknown', () => {
    expect(workspaceRelativePath('/srv/other/a.md', '/srv/repo')).toBeNull();
    expect(workspaceRelativePath('/srv/repo/a.md', undefined)).toBeNull();
  });

  it('strips the extended-length prefix and lets relative paths through', () => {
    expect(workspaceRelativePath('\\\\?\\C:\\repo\\a.md', 'C:\\repo')).toBe('a.md');
    expect(workspaceRelativePath('./reports/a.md', undefined)).toBe('reports/a.md');
  });
});

describe('Presents acceptance view', () => {
  it('previews a local handoff only when the workspace can make it relative', async () => {
    const read = vi.fn((path: string) =>
      Promise.resolve({
        path,
        size: 5,
        text: '# hi\n\nbody',
        truncated: false,
        binary: false,
        sha256: '0'.repeat(64),
      }),
    );
    const view = mount(
      <Presents load={() => Promise.resolve(ROWS)} workspace={'D:\\out'} loadFile={read} />,
    );
    await waitFor(() => !(view.container.textContent ?? '').includes('正在读取清单…'));
    const selects = [...view.container.querySelectorAll<HTMLElement>('.present-select')];
    expect(selects).toHaveLength(2);
    interact(() => {
      selects[1]?.click();
    });
    await waitFor(() => read.mock.calls.length > 0);
    await waitFor(() => view.container.querySelector('.artifact-markdown h1')?.textContent === 'hi');
    expect(read).toHaveBeenCalledWith('older.md');
    expect(view.container.querySelector('.presents-workspace-split')).not.toBeNull();
    view.unmount();
  });

  it('keeps local paths as text when no workspace was supplied', async () => {
    const view = await renderLoad(() => Promise.resolve(ROWS));
    expect(view.container.querySelector('.present-path')?.textContent).toBe('D:\\out\\report.csv');
    expect(view.container.querySelector('.present-select')).toBeNull();
    view.unmount();
  });
});