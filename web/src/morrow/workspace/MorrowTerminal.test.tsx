// 终端面板：要证明的四件事，以及一条最要紧的 —— 它复用的是 TerminalPanel，
// 不是自己又写了一遍终端。
//
// 复用这件事没法靠「看起来像」来断言，所以用例走的是真链路：给它一个假的
// connect，敲一条命令回车，再回放一帧 stdout。命令真的被送进了 socket、
// 输出真的被按行着色，这两步只有 TerminalPanel + TerminalStore 会做；
// 于是类名 .wb-term-* 一出现，就等于说「这里是那一份实现在画」。
import { describe, expect, it, vi } from 'vitest';
import type { TerminalClientFrame, TerminalServerFrame } from '../../api/core/types';
import { MorrowTerminal } from './MorrowTerminal';
import { DEMO_PRIMARY_ID, demoModel } from '../shared/demo';
import { interact, mount, typeInto } from '../../test/render';
import type { MorrowShellModel } from '../shared/types';
import type { TerminalLink } from '../../components/ide/TerminalPanel';

/** 面板只从模型里读会话 id，其余字段用 demo 模型的现成值。 */
const MODEL = demoModel(DEMO_PRIMARY_ID);
const SESSION = MODEL.activeSessionId ?? '';

function modelWith(activeSessionId: string | null): MorrowShellModel {
  return { ...MODEL, activeSessionId };
}

interface FakeSocket {
  connect: (sessionId: string) => TerminalLink;
  asked: string[];
  sent: TerminalClientFrame[];
  emit: (frame: TerminalServerFrame) => void;
  drop: (reason: string) => void;
}

/** 一条不碰网络的链路：它只记录被问了哪个会话、收到了什么。 */
function fakeSocket(): FakeSocket {
  const asked: string[] = [];
  const sent: TerminalClientFrame[] = [];
  let frames: ((frame: TerminalServerFrame) => void) | null = null;
  let closed: ((reason: string) => void) | null = null;
  const link: TerminalLink = {
    send: (frame) => {
      sent.push(frame);
    },
    close: () => undefined,
    onFrame: (listener) => {
      frames = listener;
    },
    onClose: (listener) => {
      closed = listener;
    },
  };
  return {
    connect: (sessionId) => {
      asked.push(sessionId);
      return link;
    },
    asked,
    sent,
    emit: (frame) => {
      interact(() => frames?.(frame));
    },
    drop: (reason) => {
      interact(() => closed?.(reason));
    },
  };
}

function output(stream: 'stdout' | 'stderr', text: string): TerminalServerFrame {
  return { kind: 'output', protocol: 1, stream, text };
}

function commandLine(container: HTMLElement): HTMLInputElement {
  const field = container.querySelector<HTMLInputElement>('.wb-term-input');
  if (field === null) throw new Error('the panel has no command line');
  return field;
}

describe('MorrowTerminal', () => {
  it('says there is no session instead of drawing a terminal that cannot connect', () => {
    const socket = fakeSocket();
    const view = mount(
      <MorrowTerminal model={modelWith(null)} onClose={() => undefined} connect={socket.connect} />,
    );

    // 根节点仍然是右栏的轨道，收起按钮仍然在：这是外壳依赖的形状。
    expect(view.container.querySelector('section.mo-canvas-track')?.getAttribute('aria-label')).toBe('终端');
    const empty = view.container.querySelector('.mo-canvas-empty');
    expect(empty?.textContent ?? '').toContain('没有打开中的会话');

    // 关键的一半：一句话之外不许有终端。连不上的输入行比一句话贵得多，
    // 而且它会让读者以为命令已经被接下了。
    expect(view.container.querySelector('.wb-term')).toBeNull();
    expect(view.container.querySelector('.wb-term-input')).toBeNull();
    expect(socket.asked).toEqual([]);
    view.unmount();
  });

  it('hands the session id to TerminalPanel, which opens exactly one socket for it', () => {
    const socket = fakeSocket();
    const view = mount(
      <MorrowTerminal model={modelWith(SESSION)} onClose={() => undefined} connect={socket.connect} />,
    );

    expect(view.container.querySelector('.wb-term')).not.toBeNull();
    // 会话 id 是这里唯一能搞错的东西：它来自 model.activeSessionId。
    expect(socket.asked).toEqual([SESSION]);
    view.unmount();
  });

  it('collapses through onClose', () => {
    const socket = fakeSocket();
    const onClose = vi.fn();
    const view = mount(
      <MorrowTerminal model={modelWith(SESSION)} onClose={onClose} connect={socket.connect} />,
    );
    const close = view.container.querySelector<HTMLButtonElement>('button.mo-canvas-close');
    if (close === null) throw new Error('missing close button');
    interact(() => close.click());
    expect(onClose).toHaveBeenCalledTimes(1);
    view.unmount();
  });

  it('reuses TerminalPanel: a command really runs and output is coloured by kind', () => {
    const socket = fakeSocket();
    const view = mount(
      <MorrowTerminal model={modelWith(SESSION)} onClose={() => undefined} connect={socket.connect} />,
    );

    // 输入行、工具行、日志区都是 TerminalPanel 的标记；自己写的终端不会恰好
    // 也有 .wb-term-input / .wb-term-command 这一套类名。
    expect(view.container.querySelector('.wb-term-head')).not.toBeNull();
    expect(view.container.querySelector('.wb-term-log')?.getAttribute('role')).toBe('log');

    const field = commandLine(view.container);
    typeInto(field, 'git status');
    interact(() => {
      field.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    });

    // 回车真的把一条 run 帧送进了 socket，命令回显是 TerminalStore 画的 command 行。
    expect(socket.sent).toEqual([{ kind: 'run', command: 'git status', cwd: '' }]);
    const commandRow = view.container.querySelector('.wb-term-command');
    expect(commandRow?.textContent).toBe('$ git status');

    // stdout 与 stderr 分色：两种流各画各的类，读者能一眼分开。
    socket.emit(output('stdout', 'On branch master\n'));
    socket.emit(output('stderr', 'warning: LF will be replaced\n'));
    const rows = Array.from(view.container.querySelectorAll<HTMLElement>('.wb-term-line'));
    expect(rows.map((row) => row.className)).toEqual([
      'wb-term-line wb-term-command',
      'wb-term-line wb-term-stdout',
      'wb-term-line wb-term-stderr',
    ]);
    view.unmount();
  });

  it('says why when the socket dies, instead of leaving an empty pane', () => {
    const socket = fakeSocket();
    const view = mount(
      <MorrowTerminal model={modelWith(SESSION)} onClose={() => undefined} connect={socket.connect} />,
    );
    socket.drop('forbidden');

    // 「连不上」必须说出原因，并且把输入行禁掉 —— 一个还能按的输入行是句谎话。
    const hint = view.container.querySelector('.wb-term-hint.is-dead');
    expect(hint?.textContent ?? '').toContain('forbidden');
    expect(view.container.querySelector('.wb-term-state')?.textContent).toBe('已断开');
    expect(commandLine(view.container).disabled).toBe(true);
    view.unmount();
  });
});
