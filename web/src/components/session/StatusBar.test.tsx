// 状态栏是一行小字。这里钉住的是这一行必须承载的事实与承载方式：状态词、
// 序号、连接状态、重新同步提示、流错误——任何版式改动都不许把它们弄丢。
// 像素级观感由 styles/chat/composer.css 保证，jsdom 不做布局，所以不钉像素。
import { describe, expect, it } from 'vitest';
import { StatusBar, type StatusBarProps } from './StatusBar';
import type { SessionDetail } from '../../api/core/types';
import { mount } from '../../test/render';
import '../../styles/chat/composer.css';

function session(overrides: Partial<SessionDetail> = {}): SessionDetail {
  return {
    id: 's_djypbw2a27c',
    createdAt: 1,
    updatedAt: 2,
    status: 'idle',
    lastSeq: 1,
    turns: 0,
    workspace: 'D:/work',
    model: 'deepseek-chat',
    ...overrides,
  };
}

function props(overrides: Partial<StatusBarProps> = {}): StatusBarProps {
  return {
    session: session(),
    sessionId: 's_djypbw2a27c',
    status: 'idle',
    lastSeq: 1,
    connecting: false,
    needsResync: false,
    streamError: null,
    ...overrides,
  };
}

function footerOf(container: HTMLElement): HTMLElement {
  const footer = container.querySelector('footer.status-bar');
  if (!(footer instanceof HTMLElement)) throw new Error('no status bar');
  return footer;
}

describe('StatusBar', () => {
  it('is one row of spans — nothing block-level can break the line', () => {
    const view = mount(<StatusBar {...props({ streamError: '连接被重置' })} />);
    const footer = footerOf(view.container);
    expect(footer.children.length).toBeGreaterThan(0);
    for (const child of Array.from(footer.children)) {
      expect(child.tagName).toBe('SPAN');
    }
    view.unmount();
  });

  const WORDS: [string, string][] = [
    ['idle', '空闲'],
    ['running', '运行中'],
    ['awaiting_approval', '等待审批'],
    ['ended', '已结束'],
    ['aborted', '已中止'],
  ];

  it.each(WORDS)('shows %s as %s and keeps the raw value reachable', (status, word) => {
    const view = mount(<StatusBar {...props({ status })} />);
    const footer = footerOf(view.container);
    const mode = footer.querySelector('.status-mode');
    expect(mode?.textContent).toBe(word);
    // 原始值退到 title：调试时悬停可见，事实没有丢。
    expect(mode?.getAttribute('title')).toBe(`状态：${status}`);
    // 圆点仍带原始状态类名：styles.css 按它上色。
    expect(footer.querySelector(`.status-dot.status-${status}`)).not.toBeNull();
    view.unmount();
  });

  it('shows an unknown status verbatim instead of swallowing it', () => {
    const view = mount(<StatusBar {...props({ status: 'hibernating' })} />);
    const footer = footerOf(view.container);
    expect(footer.querySelector('.status-mode')?.textContent).toBe('hibernating');
    expect(footer.querySelector('.status-dot.status-hibernating')).not.toBeNull();
    view.unmount();
  });

  it('keeps the session id out of the row but reachable on hover', () => {
    const view = mount(<StatusBar {...props()} />);
    const footer = footerOf(view.container);
    expect(footer.textContent).not.toContain('s_djypbw2a27c');
    expect(footer.getAttribute('title')).toBe('会话 s_djypbw2a27c');
    view.unmount();
  });

  it('weakens the sequence number to mono small text and follows the stream', () => {
    const view = mount(<StatusBar {...props({ lastSeq: 1 })} />);
    const seq = footerOf(view.container).querySelector('.status-seq');
    expect(seq?.classList.contains('mono')).toBe(true);
    expect(seq?.textContent).toBe('序号 1');
    expect(seq?.getAttribute('title')).toBe('最后应用的事件序号');
    view.rerender(<StatusBar {...props({ lastSeq: 42 })} />);
    expect(footerOf(view.container).querySelector('.status-seq')?.textContent).toBe('序号 42');
    view.unmount();
  });

  it('says 在线 / 连接中 / 重新同步中, resync winning, under stable class keys', () => {
    const view = mount(<StatusBar {...props()} />);
    let conn = footerOf(view.container).querySelector('.conn');
    expect(conn?.textContent).toBe('在线');
    expect(conn?.classList.contains('conn-live')).toBe(true);
    view.rerender(<StatusBar {...props({ connecting: true })} />);
    conn = footerOf(view.container).querySelector('.conn');
    expect(conn?.textContent).toBe('连接中');
    expect(conn?.classList.contains('conn-connecting')).toBe(true);
    // 两个标志同时为真时，重新同步是更紧急的事实，必须赢。
    view.rerender(<StatusBar {...props({ connecting: true, needsResync: true })} />);
    conn = footerOf(view.container).querySelector('.conn');
    expect(conn?.textContent).toBe('重新同步中');
    expect(conn?.classList.contains('conn-resyncing')).toBe(true);
    // 类名必须是英文键：早先的 conn-在线 一条样式都匹配不上。
    expect(conn?.className).not.toContain('conn-在线');
    view.unmount();
  });

  it('surfaces a stream error in the row with its full text on hover', () => {
    const view = mount(<StatusBar {...props({ streamError: '连接被重置' })} />);
    const err = footerOf(view.container).querySelector('.status-error');
    expect(err?.textContent).toBe('连接被重置');
    expect(err?.getAttribute('title')).toBe('连接被重置');
    view.unmount();
  });

  it('renders no error slot when the stream is healthy', () => {
    const view = mount(<StatusBar {...props()} />);
    expect(footerOf(view.container).querySelector('.status-error')).toBeNull();
    view.unmount();
  });

  it('falls back to a dash for the model before the session loads', () => {
    const view = mount(<StatusBar {...props({ session: null })} />);
    expect(footerOf(view.container).querySelector('.status-model')?.textContent).toBe('—');
    view.unmount();
  });
});
