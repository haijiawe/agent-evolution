// 文档页正文：markdown 走块解析器，text 按空行切段——两条路不许混。
import { describe, expect, it } from 'vitest';
import { MorrowDocPage } from './MorrowDocPage';
import { mount } from '../../test/render';

describe('MorrowDocPage', () => {
  it('renders a markdown heading as a heading, not as a literal #', () => {
    const view = mount(
      <MorrowDocPage document={{ kind: 'markdown', title: 'note.md', text: '# 标题\n\n正文' }} />,
    );
    const heading = view.container.querySelector('h2.mo-doc-heading');
    expect(heading?.textContent).toBe('标题');
    expect(view.container.textContent ?? '').not.toContain('# 标题');
    view.unmount();
  });

  it('renders a fenced block as <pre>', () => {
    const view = mount(
      <MorrowDocPage document={{ kind: 'markdown', title: 'n.md', text: '```ts\nconst x = 1;\n```' }} />,
    );
    const pre = view.container.querySelector('pre.mo-doc-code');
    expect(pre?.textContent).toContain('const x = 1;');
    view.unmount();
  });

  it('leaves a plain text file alone: # in a .txt stays #', () => {
    const view = mount(
      <MorrowDocPage document={{ kind: 'text', title: 'notes.txt', text: '# not a heading' }} />,
    );
    expect(view.container.querySelector('.mo-doc-heading')).toBeNull();
    expect(view.container.querySelector('.mo-doc-paragraph')?.textContent).toBe('# not a heading');
    view.unmount();
  });

  it('keeps the file title as the page heading in both modes', () => {
    for (const kind of ['markdown', 'text'] as const) {
      const view = mount(<MorrowDocPage document={{ kind, title: 'a.md', text: 'x' }} />);
      expect(view.container.querySelector('.mo-doc-title')?.textContent).toBe('a.md');
      view.unmount();
    }
  });
});
