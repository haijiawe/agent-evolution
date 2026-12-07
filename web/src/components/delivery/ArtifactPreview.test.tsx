import { describe, expect, it } from 'vitest';
import type { FileText } from '../../api/workspace/workbench';
import { ArtifactPreview, parseDelimited } from './ArtifactPreview';
import { mount, waitFor } from '../../test/render';

function file(text: string, extra: Partial<FileText> = {}): FileText {
  return { path: 'x', size: text.length, text, truncated: false, binary: false, sha256: '0'.repeat(64), ...extra };
}

async function render(path: string, loaded: FileText) {
  const view = mount(<ArtifactPreview path={path} loadFile={() => Promise.resolve(loaded)} />);
  await waitFor(() => view.container.textContent?.includes('正在读取文件…') === false);
  return view;
}

describe('parseDelimited', () => {
  it('handles quoted commas, escaped quotes and CRLF', () => {
    expect(parseDelimited('a,b\r\n"x,1","say ""hi"""\r\n', ',')).toEqual([
      ['a', 'b'],
      ['x,1', 'say "hi"'],
    ]);
  });

  it('bounds rows and columns so one bad line cannot lock the frame', () => {
    const rows = parseDelimited('a,b,c\n1,2,3\n4,5,6', ',', 2, 2);
    expect(rows).toEqual([['a', 'b'], ['1', '2']]);
  });
});

describe('ArtifactPreview', () => {
  it('renders markdown as markdown, not as raw source', async () => {
    const view = await render('notes.md', file('# Heading\n\nbody'));
    expect(view.container.querySelector('.artifact-markdown h1')?.textContent).toBe('Heading');
    view.unmount();
  });

  it('renders CSV as a table with a header and body', async () => {
    const view = await render('table.csv', file('name,n\nAlice,2\nBob,3'));
    const headers = [...view.container.querySelectorAll('th')].map((node) => node.textContent);
    expect(headers).toEqual(['name', 'n']);
    expect(view.container.querySelectorAll('tbody tr')).toHaveLength(2);
    view.unmount();
  });

  it('keeps broken JSON readable and says it did not parse', async () => {
    const view = await render('broken.json', file('{not json'));
    expect(view.container.textContent).toContain('JSON 解析失败');
    expect(view.container.querySelector('.artifact-pre')?.textContent).toBe('{not json');
    view.unmount();
  });

  it('pretty-prints valid JSON', async () => {
    const view = await render('ok.json', file('{"a":1}'));
    expect(view.container.querySelector('.artifact-pre')?.textContent).toContain('"a": 1');
    view.unmount();
  });

  it('sandboxes HTML and never runs its scripts', async () => {
    const view = await render('page.html', file('<script>window.__ran = true</script><p>hi</p>'));
    const frame = view.container.querySelector('iframe');
    expect(frame?.getAttribute('sandbox')).toBe('');
    expect(frame?.getAttribute('srcdoc')).toContain('<p>hi</p>');
    expect((window as unknown as { __ran?: boolean }).__ran).toBeUndefined();
    view.unmount();
  });

  it('refuses to pretend a binary is text', async () => {
    const view = await render('image.png', file('', { binary: true }));
    expect(view.container.textContent).toContain('二进制文件');
    expect(view.container.querySelector('.artifact-pre')).toBeNull();
    view.unmount();
  });

  it('says when the read was cut at the text cap', async () => {
    const view = await render('big.txt', file('part', { truncated: true }));
    expect(view.container.textContent).toContain('只显示前 1 MiB');
    view.unmount();
  });
});
