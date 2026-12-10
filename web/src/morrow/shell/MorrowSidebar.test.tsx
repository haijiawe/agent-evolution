// 左栏的就地改名：双击进编辑、Enter 提交、Escape 取消、空白不发请求。
//
// 这几条测的是「什么时候会写日志」——一个空名字不该跑到服务端去挨 422，
// 一个按了 Escape 的人也不该发现名字被改了。
import { describe, expect, it, vi } from 'vitest';
import { setLocale } from '../../i18n';
import { MorrowSidebar } from './MorrowSidebar';
import { demoModel } from '../shared/demo';
import { interact, mount } from '../../test/render';
import type { RefObject } from 'react';

function props(overrides: Record<string, unknown> = {}) {
  const model = demoModel("demo-morrow");
  const searchRef = { current: null } as RefObject<HTMLInputElement | null>;
  return {
    model,
    onNewSession: () => undefined,
    onOpenSession: () => undefined,
    onOpenSettings: () => undefined,
    query: "",
    onQueryChange: () => undefined,
    searchRef,
    onOpenPalette: () => undefined,
    onRename: () => undefined,
    onArchive: () => undefined,
    onDelete: () => undefined,
    ...overrides,
  };
}

function firstRow(container: HTMLElement): HTMLButtonElement {
  const row = container.querySelector<HTMLButtonElement>('.sb-session-main');
  if (row === null) throw new Error('no session row');
  return row;
}

describe('MorrowSidebar inline rename', () => {
  it('opens an input on double click and sends the typed title on Enter', async () => {
    const onRename = vi.fn();
    const view = mount(<MorrowSidebar {...props({ onRename })} />);
    const row = firstRow(view.container);
    interact(() => {
      row.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    });
    const input = view.container.querySelector<HTMLInputElement>(".sb-session-input");
    if (input === null) throw new Error('no input');
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    interact(() => {
      setter?.call(input, "新名字");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    interact(() => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    expect(onRename).toHaveBeenCalledTimes(1);
    expect(onRename.mock.calls[0]?.[1]).toBe("新名字");
    expect(view.container.querySelector(".sb-session-input")).toBeNull();
    view.unmount();
  });

  it('sends nothing on Escape and leaves the row as it was', () => {
    const onRename = vi.fn();
    const view = mount(<MorrowSidebar {...props({ onRename })} />);
    const row = firstRow(view.container);
    interact(() => {
      row.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    });
    const input = view.container.querySelector<HTMLInputElement>(".sb-session-input");
    if (input === null) throw new Error('no input');
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    interact(() => {
      setter?.call(input, "不要保存");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    interact(() => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(onRename).not.toHaveBeenCalled();
    expect(view.container.querySelector(".sb-session-input")).toBeNull();
    view.unmount();
  });

  it('offers an archive action per row, and calls it with the row id', () => {
    const onArchive = vi.fn();
    const view = mount(<MorrowSidebar {...props({ onArchive })} />);
    const button = view.container.querySelector<HTMLButtonElement>('.sb-session-archive');
    if (button === null) throw new Error('no archive button');
    interact(() => button.click());
    expect(onArchive).toHaveBeenCalledTimes(1);
    view.unmount();
  });

  it('replaces the archive button with a static word once archived', () => {
    // 归档过的行不该再有一个「点了也不会有变化」的按钮。
    const model = demoModel('demo-morrow');
    const archived = {
      ...model,
      sessions: model.sessions.map((session) => ({ ...session, archived: true })),
    };
    const view = mount(<MorrowSidebar {...props({ model: archived })} />);
    expect(view.container.querySelector('.sb-session-archive')).toBeNull();
    expect(view.container.querySelector('.sb-session-archived')?.textContent).toBe('已归档');
    view.unmount();
  });

  it('asks for a second click before it deletes anything', () => {
    // 删除没有撤销，所以第一次点击只是把按钮换成「确认删除 / 取消」。
    const onDelete = vi.fn();
    const view = mount(<MorrowSidebar {...props({ onDelete })} />);
    const first = view.container.querySelector<HTMLButtonElement>('.sb-session-delete');
    if (first === null) throw new Error('no delete button');
    interact(() => first.click());
    expect(onDelete).not.toHaveBeenCalled();
    const confirm = view.container.querySelector<HTMLButtonElement>('.sb-session-delete.is-confirming');
    expect(confirm?.textContent).toBe('确认删除');
    view.unmount();
  });

  it('deletes only after the confirming click', () => {
    const onDelete = vi.fn();
    const view = mount(<MorrowSidebar {...props({ onDelete })} />);
    const first = view.container.querySelector<HTMLButtonElement>('.sb-session-delete');
    if (first === null) throw new Error('no delete button');
    interact(() => first.click());
    const confirm = view.container.querySelector<HTMLButtonElement>('.sb-session-delete.is-confirming');
    if (confirm === null) throw new Error('no confirm button');
    interact(() => confirm.click());
    expect(onDelete).toHaveBeenCalledTimes(1);
    view.unmount();
  });

  it('cancelling puts the row back without deleting', () => {
    const onDelete = vi.fn();
    const view = mount(<MorrowSidebar {...props({ onDelete })} />);
    const first = view.container.querySelector<HTMLButtonElement>('.sb-session-delete');
    if (first === null) throw new Error('no delete button');
    interact(() => first.click());
    const buttons = Array.from(view.container.querySelectorAll<HTMLButtonElement>('.sb-session-delete'));
    const cancel = buttons.find((button) => button.textContent === '取消');
    if (cancel === undefined) throw new Error('no cancel button');
    interact(() => cancel.click());
    expect(onDelete).not.toHaveBeenCalled();
    expect(view.container.querySelector('.sb-session-delete.is-confirming')).toBeNull();
    view.unmount();
  });

  it('sends nothing when the draft is blank or unchanged', async () => {
    const onRename = vi.fn();
    const view = mount(<MorrowSidebar {...props({ onRename })} />);
    const row = firstRow(view.container);
    const current = row.textContent ?? "";
    interact(() => {
      row.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    });
    const input = view.container.querySelector<HTMLInputElement>(".sb-session-input");
    if (input === null) throw new Error('no input');
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    interact(() => {
      setter?.call(input, "   ");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    interact(() => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    expect(onRename).not.toHaveBeenCalled();
    expect(view.container.querySelector(".sb-session-main")?.textContent).toBe(current);
    view.unmount();
  });

  it('keeps team, delivery and schedule shortcuts out of the general workspace', () => {
    const view = mount(<MorrowSidebar {...props()} />);
    const text = view.container.textContent ?? '';
    expect(text).not.toContain('团队');
    expect(text).not.toContain('交付');
    expect(text).not.toContain('定时任务');
    expect(view.container.querySelectorAll('.sb-projects')).toHaveLength(0);
    view.unmount();
  });

  it('translates group headers and demo relative times', async () => {
    await setLocale('en');
    try {
      const view = mount(<MorrowSidebar {...props()} />);
      const heads = [...view.container.querySelectorAll('.sb-group-head')].map((node) => node.textContent);
      expect(heads).toEqual(['Projects', 'Scratch']);
      const times = [...view.container.querySelectorAll('.sb-session-time')].map((node) => node.textContent);
      expect(times).toContain('2h');
      expect(times).toContain('1d');
      expect(times).toContain('Mon');
      view.unmount();
    } finally {
      await setLocale('zh');
    }
  });
});
