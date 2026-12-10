// Block renderer. Each block is its own memoized component, so a streaming row
// re-renders only the tail block that changed, not the whole message.
import { memo, useMemo, useState, useSyncExternalStore, type ReactNode } from 'react';
import { parseBlocksCached, type Block } from '../../markdown/parse';

const SAFE_URL = /^(https?:|mailto:|\/|#)/i;

/**
 * 消息里的 `[名字](相对路径)`：这是代码代理最常说的一句话的形式——「我改了
 * `src/main.rs`」。它的 href 过不了 SAFE_URL（那是给网址用的），原来会降级成纯
 * 文本，于是点了没反应。
 *
 * 打开文件这件事只有右栏知道怎么做，所以这里不留实现，只留一个可注册的钩子：
 * 没人注册就保持原样（纯文本），注册了就变成可点的文件链接。这样 Markdown
 * 不必知道会话、工作区或面板的存在。
 */
type FileLinkOpener = (path: string) => boolean;

let fileLinkOpener: FileLinkOpener | null = null;

/**
 * HTTP(S) 链接的注册钩子。与应用里的「文件链接」分开：链接打开方式是一个
 * 用户偏好，Markdown 不应该知道侧栏或路由；返回 true 表示这次点击已经被
 * 接管，调用方要阻止浏览器默认的新标签页行为。
 */
type ExternalLinkOpener = (url: string) => boolean;

let externalLinkOpener: ExternalLinkOpener | null = null;
const openerWatchers = new Set<() => void>();

/**
 * 注册者是在挂载之后才出现的（ChatViewHost 的 effect），而块是 memo 的：只改
 * 模块变量不会让已经画出来的那一段重画，于是第一次渲染的那些链接永远停在纯
 * 文本上。所以注册要能被订阅——块用 useSyncExternalStore 听这一次变化。
 */
export function setFileLinkOpener(opener: FileLinkOpener | null): void {
  if (fileLinkOpener === opener) return;
  fileLinkOpener = opener;
  for (const watcher of openerWatchers) watcher();
}

export function subscribeFileLinkOpener(watcher: () => void): () => void {
  openerWatchers.add(watcher);
  return () => { openerWatchers.delete(watcher); };
}

export function currentFileLinkOpener(): FileLinkOpener | null {
  return fileLinkOpener;
}

/** 注册外链打开方式；返回 true 表示这次点击已经由应用处理。 */
export function setExternalLinkOpener(opener: ExternalLinkOpener | null): void {
  externalLinkOpener = opener;
}

export function currentExternalLinkOpener(): ExternalLinkOpener | null {
  return externalLinkOpener;
}

/** 像不像一个工作区里的相对路径：没有协议、不是锚、带扩展名或斜杠。 */
export function looksLikeFilePath(href: string): boolean {
  if (href === '' || href.startsWith('#') || /^[a-z][a-z0-9+.-]*:/i.test(href)) return false;
  return href.includes('/') || /\.[a-z0-9]{1,8}$/i.test(href);
}

/** Split one line into text, `code`, **bold**, *italic* and [links](url). */
export function inlineNodes(text: string, keyPrefix = 'i', opener: FileLinkOpener | null = null): ReactNode[] {
  const nodes: ReactNode[] = [];
  const pattern = /(`[^`]*`)|(\*\*[^*]+\*\*)|(__[^_]+__)|(\*[^*\n]+\*)|(_[^_\n]+_)|(\[[^\]]+\]\([^)\s]+\))/g;
  let cursor = 0;
  let match: RegExpExecArray | null;
  let at = 0;
  while ((match = pattern.exec(text)) !== null) {
    if (match.index > cursor) nodes.push(text.slice(cursor, match.index));
    const token = match[0];
    const key = `${keyPrefix}-${String(at)}`;
    at += 1;
    if (token.startsWith('`')) {
      nodes.push(
        <code key={key} className="md-code">
          {token.slice(1, -1)}
        </code>,
      );
    } else if (token.startsWith('**') || token.startsWith('__')) {
      nodes.push(<strong key={key}>{token.slice(2, -2)}</strong>);
    } else if (token.startsWith('[')) {
      const split = token.indexOf('](');
      const label = token.slice(1, split);
      const href = token.slice(split + 2, -1);
      const openable = opener !== null && looksLikeFilePath(href);
      nodes.push(
        SAFE_URL.test(href) ? (
          <a
            key={key}
            href={href}
            target="_blank"
            rel="noreferrer noopener"
            onClick={(event) => {
              // 只接管普通左键：中键、Ctrl/Cmd/Shift+点击仍交给浏览器，
              // 读者明确要开新窗口时不要替他改主意。
              if (
                event.defaultPrevented
                || event.button !== 0
                || event.metaKey
                || event.ctrlKey
                || event.shiftKey
                || event.altKey
                || !/^https?:/i.test(href)
              ) {
                return;
              }
              const opener = externalLinkOpener;
              if (opener !== null && opener(href)) event.preventDefault();
            }}
          >
            {label}
          </a>
        ) : openable ? (
          <a
            key={key}
            href="#"
            className="md-file-link"
            onClick={(event) => {
              event.preventDefault();
              // 打开不了也把地址留在链接上：下一次点击还能再试，而不是一次失败
              // 就把这段文字变成死的。
              opener(href);
            }}
          >
            {label}
          </a>
        ) : (
          <span key={key}>{label}</span>
        ),
      );
    } else {
      nodes.push(<em key={key}>{token.slice(1, -1)}</em>);
    }
    cursor = match.index + token.length;
  }
  if (cursor < text.length) nodes.push(text.slice(cursor));
  return nodes;
}

/** Everything after the first newline of a paragraph keeps its line breaks. */
function textWithBreaks(
  text: string,
  keyPrefix: string,
  opener: FileLinkOpener | null = null,
): ReactNode[] {
  const out: ReactNode[] = [];
  text.split('\n').forEach((line, index) => {
    if (index > 0) out.push(<br key={`${keyPrefix}-br-${String(index)}`} />);
    out.push(...inlineNodes(line, `${keyPrefix}-${String(index)}`, opener));
  });
  return out;
}

/** DSH 聊天切片接进来的 fence 工具条标签；不给就没有工具条，行为与原来相同。 */
export interface FenceLabels {
  copyLabel: string;
  copiedLabel: string;
  codeLabel: string;
  wrapLabel: string;
  unwrapLabel: string;
}

const FenceView = memo(function FenceView({ block, labels }: { block: Extract<Block, { kind: 'code' }>; labels: FenceLabels }) {
  const [copied, setCopied] = useState(false);
  const [wrap, setWrap] = useState(false);
  const copy = (): void => {
    const clipboard = navigator.clipboard;
    if (!clipboard) return;
    void clipboard
      .writeText(block.code)
      .then(() => {
        setCopied(true);
        window.setTimeout(() => setCopied(false), 1500);
      })
      .catch(() => {
        // 剪贴板被拒时不谎报「已复制」：按钮保持原文案。
      });
  };
  return (
    <div className="md-fence">
      <div className="md-fence-bar">
        <span className="md-fence-lang">{block.lang || labels.codeLabel}</span>
        <span className="md-fence-actions">
          <button type="button" className="md-fence-btn" aria-pressed={wrap} onClick={() => setWrap((w) => !w)}>
            {wrap ? labels.unwrapLabel : labels.wrapLabel}
          </button>
          <button type="button" className="md-fence-btn" onClick={copy}>
            {copied ? labels.copiedLabel : labels.copyLabel}
          </button>
        </span>
      </div>
      <pre className={`md-pre${block.open ? ' md-pre-open' : ''}${wrap ? ' md-pre-wrap' : ''}`}>
        <code className="md-codeblock">{block.code}</code>
      </pre>
    </div>
  );
});

const BlockView = memo(function BlockView({ block, fenceLabels }: { block: Block; fenceLabels?: FenceLabels }) {
  // 订阅「有没有人能把路径打开」：注册发生在挂载之后，不订阅的话第一次画出的
  // 那些块会永远停在纯文本上。
  const opener = useSyncExternalStore(subscribeFileLinkOpener, currentFileLinkOpener, currentFileLinkOpener);
  switch (block.kind) {
    case 'heading': {
      const Tag = `h${String(block.level)}` as 'h1' | 'h2' | 'h3' | 'h4' | 'h5' | 'h6';
      return <Tag className="md-heading">{inlineNodes(block.text, 'h', opener)}</Tag>;
    }
    case 'paragraph':
      return <p className="md-paragraph">{textWithBreaks(block.text, 'p', opener)}</p>;
    case 'code':
      return fenceLabels ? (
        <FenceView block={block} labels={fenceLabels} />
      ) : (
        <pre className={`md-pre${block.open ? ' md-pre-open' : ''}`}>
          <code className="md-codeblock">{block.code}</code>
        </pre>
      );
    case 'list': {
      const items = block.items.map((item, index) => (
        <li key={`li-${String(index)}`}>{inlineNodes(item, `li-${String(index)}`, opener)}</li>
      ));
      return block.ordered ? <ol className="md-list">{items}</ol> : <ul className="md-list">{items}</ul>;
    }
    case 'quote':
      return <blockquote className="md-quote">{textWithBreaks(block.text, 'q', opener)}</blockquote>;
    case 'rule':
      return <hr className="md-rule" />;
  }
});

export const Markdown = memo(function Markdown({ text, fenceLabels }: { text: string; fenceLabels?: FenceLabels }) {
  // Parsing is cached by exact source, so a re-render of unchanged text is free.
  const blocks = useMemo(() => parseBlocksCached(text), [text]);
  return (
    <div className="markdown">
      {blocks.map((block, index) => (
        <BlockView key={`${String(index)}-${block.kind}`} block={block} fenceLabels={fenceLabels} />
      ))}
    </div>
  );
});