// Derived from youyuwangzi0001/Morrow@1cc508d (MIT). See ../LICENSE.
//
// 画布的文档页正文。抽出来是因为这两条渲染路径不一样：
//   * `markdown` 走本树已有的块解析器（web/src/markdown/parse.ts），标题、列表、
//     代码块都真的按块画；
//   * `text` 按空行切段落，不做任何语法解释——一个 .txt 里写 `# 号` 就是 `# 号`。
//
// 之前这两条合并成「按 \n\n 切段」，于是 .md 文件的 `# 标题` 会显示成字面量。
import type { JSX } from 'react';
import { parseBlocksCached } from '../../markdown/parse';
import { inline } from '../shared/inline';
import type { MorrowCanvasModel } from '../shared/types';

export interface MorrowDocPageProps {
  document: MorrowCanvasModel['document'];
}

export function MorrowDocPage({ document }: MorrowDocPageProps): JSX.Element {
  const text = document.text ?? '';
  if (document.kind === 'markdown') {
    const blocks = parseBlocksCached(text);
    return (
      <article className="mo-doc-page">
        <h1 className="mo-doc-title">{document.title}</h1>
        {blocks.map((block, index) => {
          const key = 'b' + String(index);
          switch (block.kind) {
            case 'heading': {
              const Tag = ('h' + String(Math.min(block.level + 1, 4))) as 'h2' | 'h3' | 'h4';
              return <Tag key={key} className="mo-doc-heading">{inline(block.text, key)}</Tag>;
            }
            case 'code':
              return (
                <pre key={key} className="mo-doc-code">
                  <code>{block.code}</code>
                </pre>
              );
            case 'list': {
              const Tag = block.ordered ? 'ol' : 'ul';
              return (
                <Tag key={key} className="mo-doc-list">
                  {block.items.map((item, itemIndex) => (
                    <li key={key + '-' + String(itemIndex)}>{inline(item, key + String(itemIndex))}</li>
                  ))}
                </Tag>
              );
            }
            case 'quote':
              return <blockquote key={key} className="mo-doc-quote">{inline(block.text, key)}</blockquote>;
            case 'rule':
              return <hr key={key} className="mo-doc-rule" />;
            default:
              return <p key={key} className="mo-doc-paragraph">{inline(block.text, key)}</p>;
          }
        })}
      </article>
    );
  }
  return (
    <article className="mo-doc-page">
      <h1 className="mo-doc-title">{document.title}</h1>
      {text.split('\n\n').map((paragraph, index) => (
        <p key={index} className="mo-doc-paragraph">
          {paragraph}
        </p>
      ))}
    </article>
  );
}
