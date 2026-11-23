import { describe, expect, it, vi } from 'vitest';
import type { ApprovalDecision, PendingApproval } from '../api/types';
import { ApprovalDialog } from './ApprovalDialog';
import { flush, interact, mount, typeInto } from '../test/render';

const pending: PendingApproval = {
  approvalId: 'apr-1',
  callId: 'call-9',
  tool: 'shell',
  args: { cmd: 'rm -rf build' },
  reason: 'shell writes outside the workspace sandbox',
  requestedAt: 1_700_000_000_000,
};

function click(container: HTMLElement, label: string): void {
  interact(() => {
    const button = Array.from(container.querySelectorAll('button')).find(
      (candidate) => candidate.textContent === label,
    );
    if (button === undefined) throw new Error(`no button labelled ${label}`);
    button.dispatchEvent(new MouseEvent('click', { bubbles: true }));
  });
}

describe('ApprovalDialog', () => {
  it('shows the tool, callId and args it is asking about', () => {
    const view = mount(<ApprovalDialog pending={pending} onDecide={() => undefined} />);
    const text = view.container.textContent ?? '';
    expect(text).toContain('shell');
    expect(text).toContain('call-9');
    expect(text).toContain('apr-1');
    expect(text).toContain('rm -rf build');
    view.unmount();
  });

  it('cannot double-submit: two clicks in one tick reach onDecide once', async () => {
    const decided: ApprovalDecision[] = [];
    let resolve: (() => void) | undefined;
    const gate = new Promise<void>((done) => {
      resolve = done;
    });
    const onDecide = (decision: ApprovalDecision): Promise<void> => {
      decided.push(decision);
      return gate;
    };

    const view = mount(<ApprovalDialog pending={pending} onDecide={onDecide} />);
    click(view.container, '允许');
    expect(decided).toEqual(['allow']);

    // Buttons are disabled while the request is in flight, and their label says so.
    expect(view.container.textContent).toContain('正在提交…');
    const buttons = Array.from(view.container.querySelectorAll('button'));
    expect(buttons.length).toBeGreaterThan(0);
    expect(buttons.every((button) => (button as HTMLButtonElement).disabled)).toBe(true);

    // Even if a click is dispatched past the disabled attribute (a synthetic
    // click, or a second event already queued in the same tick), the ref guard
    // keeps it from reaching the network.
    interact(() => {
      for (const button of buttons) {
        button.dispatchEvent(new MouseEvent('click', { bubbles: true }));
      }
    });
    expect(decided).toEqual(['allow']);

    resolve?.();
    await flush();
    view.unmount();
  });

  it('sends the optional note with the decision', async () => {
    const calls: { decision: ApprovalDecision; note?: string }[] = [];
    const view = mount(
      <ApprovalDialog
        pending={pending}
        onDecide={(decision, note) => {
          calls.push(note === undefined ? { decision } : { decision, note });
        }}
      />,
    );
    const textarea = view.container.querySelector('textarea');
    if (textarea === null) throw new Error('no note textarea');
    typeInto(textarea, 'only inside build/');
    click(view.container, '拒绝');
    await flush();
    expect(calls).toEqual([{ decision: 'deny', note: 'only inside build/' }]);
    view.unmount();
  });

  it('surfaces a failed decision and re-enables the buttons', async () => {
    const onDecide = vi.fn(() => Promise.reject(new Error('conflict: already decided')));
    const view = mount(<ApprovalDialog pending={pending} onDecide={onDecide} />);
    click(view.container, '允许');
    await flush();
    expect(view.container.textContent).toContain('conflict: already decided');
    const buttons = Array.from(view.container.querySelectorAll('button'));
    expect(buttons.every((button) => (button as HTMLButtonElement).disabled)).toBe(false);
    view.unmount();
  });

  it('renders an ask_user request as a question, not a permission', () => {
    const question: PendingApproval = {
      approvalId: 'apr-2',
      callId: 'call-10',
      tool: 'ask_user',
      reason: 'which database should the migration target?',
      requestedAt: 1_700_000_000_000,
    };
    const view = mount(<ApprovalDialog pending={question} onDecide={() => undefined} />);
    const text = view.container.textContent ?? '';
    expect(text).toContain('代理在问你');
    expect(text).not.toContain('需要审批');
    expect(text).toContain('which database should the migration target?');
    expect(text).toContain('回答（必填）');
    expect(text).toContain('不回答');
    view.unmount();
  });

  it('refuses to submit an empty answer to a question', async () => {
    const question: PendingApproval = {
      approvalId: 'apr-3',
      callId: 'call-11',
      tool: 'ask_user',
      reason: 'which database?',
      requestedAt: 1_700_000_000_000,
    };
    const decided = vi.fn();
    const view = mount(<ApprovalDialog pending={question} onDecide={decided} />);
    click(view.container, '回答');
    await flush();
    expect(decided).not.toHaveBeenCalled();
    expect(view.container.textContent).toContain('请先写下回答');
    const textarea = view.container.querySelector('textarea');
    if (textarea === null) throw new Error('no answer textarea');
    typeInto(textarea, 'postgres');
    click(view.container, '回答');
    await flush();
    expect(decided).toHaveBeenCalledWith('allow', 'postgres');
    view.unmount();
  });
});
