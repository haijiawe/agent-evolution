// Derived from youyuwangzi0001/Morrow@1cc508d (MIT). See ../LICENSE.
//
// 对话流（Wave 3）：用户气泡、assistant 正文、思考行、工具组、计划条。
// 结构取自 Morrow 的 features/chat.tsx，但去掉了 useAppStore、消息发送与模型选择；
// 这里只把 MorrowMessage 画出来，滚动与贴底由本文件的容器负责。
import { useEffect, useRef, useState, useSyncExternalStore } from 'react';
import type { JSX } from 'react';
import { parseBlocksCached } from '../../markdown/parse';
import { inline } from '../shared/inline';
import type { ExecItem, MorrowMessage, MorrowShellModel } from '../shared/types';
import { t as ui } from '../../i18n';
import { preferencesStore } from '../../state/preferences/preferences';
import type { ProcessDetail } from '../../state/preferences/preferences';

export interface MorrowConversationProps {
  model: MorrowShellModel;
  /** 空态文案；没有会话时说的是真话，不是营销词。 */
  emptyHint?: string;
}

function StatusDot({ status }: { status: ExecItem['status'] }): JSX.Element {
  return <span className={'mo-exec-dot is-' + status} aria-hidden="true" />;
}

function ExecGroup({
  message,
  openByDefault,
}: {
  message: Extract<MorrowMessage, { kind: 'exec' }>;
  openByDefault: boolean;
}): JSX.Element {
  const [open, setOpen] = useState(openByDefault);
  useEffect(() => {
    setOpen(openByDefault);
  }, [openByDefault]);
  const count = message.items.length;
  return (
    <section className="mo-exec">
      <button
        type="button"
        className="mo-exec-head"
        aria-expanded={open}
        onClick={() => {
          setOpen((was) => !was);
        }}
      >
        <StatusDot status={message.status} />
        <span className="mo-exec-title mo-truncate">{message.title}</span>
        <span className="mo-exec-count mo-mono">{count}</span>
        <span className="mo-exec-chevron" aria-hidden="true">{open ? '−' : '+'}</span>
      </button>
      {open ? (
        <ul className="mo-exec-items">
          {message.items.map((item) => (
            <li key={item.id} className="mo-exec-item">
              <StatusDot status={item.status} />
              <span className="mo-mono mo-truncate">{item.label}</span>
            </li>
          ))}
        </ul>
      ) : null}
    </section>
  );
}

/**
 * assistant 正文按块渲染：Morrow 的 assistant 消息走 Markdown，而这里原来是把
 * 整段文本塞进一个 <p>，于是 ``` 代码块和 # 标题都变成了字面量。
 * 复用本树已有的块解析器（web/src/markdown/parse.ts），不新写解析器。
 */
function AssistantBody({ text, streaming }: { text: string; streaming: boolean }): JSX.Element {
  const blocks = parseBlocksCached(text);
  return (
    <div className="mo-assistant-body">
      {blocks.map((block, index) => {
        const key = 'b' + String(index);
        switch (block.kind) {
          case 'heading': {
            const Tag = ('h' + String(Math.min(block.level, 4))) as 'h1' | 'h2' | 'h3' | 'h4';
            return <Tag key={key} className="mo-md-heading">{inline(block.text, key)}</Tag>;
          }
          case 'code':
            return (
              <pre key={key} className="mo-md-code">
                <code>{block.code}</code>
              </pre>
            );
          case 'list': {
            const Tag = block.ordered ? 'ol' : 'ul';
            return (
              <Tag key={key} className="mo-md-list">
                {block.items.map((item, itemIndex) => (
                  <li key={key + '-' + String(itemIndex)}>{inline(item, key + String(itemIndex))}</li>
                ))}
              </Tag>
            );
          }
          case 'quote':
            return <blockquote key={key} className="mo-md-quote">{inline(block.text, key)}</blockquote>;
          case 'rule':
            return <hr key={key} className="mo-md-rule" />;
          default:
            return <p key={key}>{inline(block.text, key)}</p>;
        }
      })}
      {streaming ? <span className="mo-caret" aria-hidden="true" /> : null}
    </div>
  );
}

/**
 * 思考行：默认折叠成一行「思考了 N 秒」，展开可见内容。
 * 搬自 Morrow 的 features/chat.tsx::ThinkingBlock（第 346-400 行），去掉它的
 * 流式计时器与实时秒数——本模型里没有 startedAt，只有 done 与文本。
 */
function ThinkingRow({
  message,
  openByDefault,
}: {
  message: Extract<MorrowMessage, { kind: 'thinking' }>;
  openByDefault: boolean;
}): JSX.Element | null {
  const [open, setOpen] = useState(openByDefault);
  useEffect(() => {
    setOpen(openByDefault);
  }, [openByDefault]);
  if (message.text.trim() === '' && message.done) return null;
  return (
    <article className="mo-msg mo-msg-thinking">
      <div className="mo-thinking">
        <button
          type="button"
          className="mo-thinking-head"
          aria-expanded={open}
          onClick={() => {
            setOpen((was) => !was);
          }}
        >
          <span className="mo-thinking-rail" aria-hidden="true" />
          <span className="mo-thinking-label">{message.done ? ui('morrow.chat.thinking') : ui('morrow.chat.thinkingActive')}</span>
          {message.done ? null : <span className="mo-thinking-pulse" aria-hidden="true" />}
          <span className="mo-thinking-chevron" aria-hidden="true">
            {open ? '−' : '+'}
          </span>
        </button>
        {open ? <div className="mo-thinking-body">{message.text.trim() === '' ? ui('morrow.chat.thinkingActive') : message.text}</div> : null}
      </div>
    </article>
  );
}

function Message({
  message,
  process,
}: {
  message: MorrowMessage;
  process: ProcessDetail;
}): JSX.Element {
  switch (message.kind) {
    case 'user':
      return (
        <article className="mo-msg mo-msg-user">
          <p className="mo-user-bubble">{message.text}</p>
        </article>
      );
    case 'assistant':
      return (
        <article className="mo-msg mo-msg-assistant">
          <AssistantBody text={message.text} streaming={message.streaming === true} />
        </article>
      );
    case 'thinking':
      return <ThinkingRow message={message} openByDefault={process === 'verbose'} />;
    case 'exec':
      return (
        <article className="mo-msg mo-msg-exec">
          <ExecGroup message={message} openByDefault={process === 'verbose'} />
        </article>
      );
    case 'plan':
      return (
        <article className="mo-msg mo-msg-plan">
          <span className="mo-plan-inline">
            {ui('morrow.chat.plan', { v1: String(message.done), v2: String(message.total) })}
          </span>
        </article>
      );
    case 'error':
      // 错误是日志里的一行，不是横幅：它在时间线上的位置就是它发生的位置。
      return (
        <article className="mo-msg mo-msg-error">
          <span className="mo-error-mark" aria-hidden="true" />
          <p className="mo-error-text">{message.message}</p>
          {message.retryable === true ? <span className="mo-error-hint mo-mono">{ui('morrow.chat.retryable')}</span> : null}
        </article>
      );
    case 'turn':
      // 轮次分隔：一条细线加一个序号，Morrow 的对话流按轮分段。
      return (
        <article className="mo-msg mo-msg-turn" aria-label={ui('morrow.chat.turn', { v1: String(message.turn) })}>
          <span className="mo-turn-rule" aria-hidden="true" />
          <span className="mo-turn-label mo-mono">{ui('morrow.chat.turn', { v1: String(message.turn) })}</span>
          <span className="mo-turn-rule" aria-hidden="true" />
        </article>
      );
  }
}

/**
 * 设置页的过程可见性三档，在 Morrow 宿主的独立渲染器里也必须生效：
 * - brief：只留对话正文与错误；工具、思考、轮次分隔都收起。
 * - standard：工具卡与思考行保留，但默认折成一行；轮次分隔可见。
 * - verbose：思考与工具组默认展开。
 */
function visibleMessages(messages: MorrowMessage[], process: ProcessDetail): MorrowMessage[] {
  if (process !== 'brief') return messages;
  return messages.filter((message) => message.kind === 'user' || message.kind === 'assistant' || message.kind === 'error');
}

/**
 * 自动贴底，但只在读者本来就在底部时。
 *
 * 用户向上滚动之后不再抢滚动条：把他拽回底部，等于让他没法读上面的内容。
 * 判据是「离底距离小于一屏的 10% 或 48px」，与 Agent Evolution 现有 chatScroll 同义。
 */
export function MorrowConversation({ model, emptyHint }: MorrowConversationProps): JSX.Element {
  const scroller = useRef<HTMLDivElement | null>(null);
  const stick = useRef(true);
  const preferences = useSyncExternalStore(
    preferencesStore().subscribe,
    preferencesStore().getSnapshot,
    preferencesStore().getSnapshot,
  );
  const messages = visibleMessages(model.messages, preferences.process);

  useEffect(() => {
    const box = scroller.current;
    if (box === null || !stick.current) return;
    box.scrollTop = box.scrollHeight;
  }, [model.messages, model.title, preferences.process]);

  return (
    <div
      className="app-scroll"
      ref={scroller}
      onScroll={(event) => {
        const box = event.currentTarget;
        const distance = box.scrollHeight - box.scrollTop - box.clientHeight;
        stick.current = distance < Math.max(48, box.clientHeight * 0.1);
      }}
    >
      <div className="mo-column">
        {model.messages.length === 0 ? (
          <div className="mo-empty">
            <p className="mo-empty-title">{ui('morrow.chat.emptyTitle')}</p>
            <p className="mo-empty-hint">{emptyHint ?? ui('morrow.chat.emptyHint')}</p>
          </div>
        ) : (
          messages.map((message) => <Message key={message.id} message={message} process={preferences.process} />)
        )}
      </div>
    </div>
  );
}