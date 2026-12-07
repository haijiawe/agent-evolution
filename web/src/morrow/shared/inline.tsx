// Derived from youyuwangzi0001/Morrow@1cc508d (MIT). See ../LICENSE.
//
// 段内联：粗体、行内代码、链接。三种，其余原样。不做 HTML。
//
// 为什么单独一个文件：对话流（MorrowConversation）与画布文档页（MorrowDocPage）
// 都要渲染 markdown 的段内语法，各自写一份的时候改一处不会影响另一处——
// 两份一模一样的东西迟早会走散。抽出来之后它们只有一个实现。
import type { JSX } from 'react';

/**
 * 把一段纯文本切成 React 节点。`keyPrefix` 只用来生成稳定的 key：
 * 调用方传自己在那一屏里的位置，别传索引，否则同一段文字在两处会撞 key。
 */
export function inline(text: string, keyPrefix: string): JSX.Element[] {
  const out: JSX.Element[] = [];
  const pattern = /\*\*([^*]+)\*\*|`([^`]+)`|\[([^\]]+)\]\((https?:[^)\s]+)\)/g;
  let cursor = 0;
  let index = 0;
  for (const match of text.matchAll(pattern)) {
    const at = match.index ?? 0;
    if (at > cursor) out.push(<span key={keyPrefix + '-t' + String(index++)}>{text.slice(cursor, at)}</span>);
    if (match[1] !== undefined) {
      out.push(<strong key={keyPrefix + '-b' + String(index++)}>{match[1]}</strong>);
    } else if (match[2] !== undefined) {
      out.push(<code key={keyPrefix + '-c' + String(index++)} className="mo-inline-code">{match[2]}</code>);
    } else if (match[3] !== undefined && match[4] !== undefined) {
      out.push(
        <a key={keyPrefix + '-a' + String(index++)} href={match[4]} target="_blank" rel="noreferrer noopener">
          {match[3]}
        </a>,
      );
    }
    cursor = at + match[0].length;
  }
  if (cursor < text.length) out.push(<span key={keyPrefix + '-t' + String(index++)}>{text.slice(cursor)}</span>);
  return out;
}
