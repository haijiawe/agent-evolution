// New-session page: card grouping and selection, the create payload, and the
// states in which creating would be a lie (empty catalog, error, in flight).
import { afterEach, describe, expect, it } from 'vitest';
import { interact, mount, typeInto, type Mounted } from '../../test/render';
import type { WorkbenchInfo } from '../../api/core/protocol';
import { NewSessionPage, canCreate, type CreateRequest, type NewSessionPageProps } from './NewSessionPage';

let live: Mounted | null = null;

afterEach(() => {
  live?.unmount();
  live = null;
});

function pack(partial: Partial<WorkbenchInfo> & { slug: string }): WorkbenchInfo {
  return {
    name: partial.slug,
    description: '一个能力包',
    emoji: '🧰',
    dock: 'none',
    tabs: [],
    tools: ['*'],
    deny: [],
    skills: [],
    experts: [],
    builtin: true,
    path: 'D:\\agent-evolution\\workbenches\\' + partial.slug,
    ...partial,
  };
}

const PACKS: WorkbenchInfo[] = [
  pack({ slug: 'general', name: '通用', emoji: '🌱', builtin: true }),
  pack({
    slug: 'coder',
    name: '编码',
    emoji: '🛠',
    builtin: false,
    description: '写代码、跑测试、看差异。'.repeat(20),
  }),
];

function props(overrides: Partial<NewSessionPageProps> = {}): NewSessionPageProps {
  return {
    packs: PACKS,
    approvals: ['never', 'web', 'always'],
    defaultApprove: 'web',
    loading: false,
    error: null,
    creating: false,
    createError: null,
    workspaces: ['D:\\agent-evolution', 'D:\\notes'],
    defaultSlug: 'general',
    onCreate: () => undefined,
    onRetry: () => undefined,
    ...overrides,
  };
}

function card(container: HTMLElement, slug: string): HTMLElement {
  const found = container.querySelector(`[data-slug="${slug}"]`);
  if (found === null) throw new Error(`no card for ${slug}`);
  return found as HTMLElement;
}

describe('NewSessionPage', () => {
  it('splits packs into built-in and custom groups with the default highlighted', () => {
    live = mount(<NewSessionPage {...props()} />);
    const { container } = live;
    const legends = [...container.querySelectorAll('.nav-pack-group legend')].map((l) => l.textContent);
    expect(legends).toEqual(['内置', '自定义']);

    const selected = container.querySelector('.nav-card-selected') as HTMLElement;
    expect(selected.dataset['slug']).toBe('general');
    expect(selected.getAttribute('aria-pressed')).toBe('true');
    expect(selected.textContent).toContain('默认');
    // The full description is on the title even when the body is clamped.
    expect(card(container, 'coder').getAttribute('title')).toBe('写代码、跑测试、看差异。'.repeat(20));
  });

  it('selects a card by clicking its body and moves the highlight', () => {
    const requests: CreateRequest[] = [];
    live = mount(<NewSessionPage {...props({ onCreate: (req) => requests.push(req) })} />);
    const { container } = live;
    interact(() => card(container, 'coder').click());

    expect(card(container, 'coder').className).toContain('nav-card-selected');
    expect(card(container, 'coder').getAttribute('aria-pressed')).toBe('true');
    expect(card(container, 'general').className).not.toContain('nav-card-selected');

    const input = container.querySelector('.nav-input') as HTMLInputElement;
    typeInto(input, '  D:\\agent-evolution  ');
    const button = container.querySelector('.nav-create') as HTMLButtonElement;
    interact(() => button.click());

    expect(requests).toEqual([{ workspace: 'D:\\agent-evolution', workbench: 'coder', model: '', approve: 'web' }]);
  });

  it('sends the trimmed model and keeps the chosen slug', () => {
    const requests: CreateRequest[] = [];
    live = mount(<NewSessionPage {...props({ onCreate: (req) => requests.push(req) })} />);
    const { container } = live;
    const inputs = container.querySelectorAll('.nav-input');
    typeInto(inputs[0] as HTMLInputElement, 'D:\\work');
    typeInto(inputs[1] as HTMLInputElement, '  claude-x  ');
    interact(() => (container.querySelector('.nav-create') as HTMLElement).click());
    expect(requests).toEqual([{ workspace: 'D:\\work', workbench: 'general', model: 'claude-x', approve: 'web' }]);
  });

  it('offers recent workspaces through a datalist and one-click chips', () => {
    live = mount(<NewSessionPage {...props()} />);
    const { container } = live;
    const input = container.querySelector('.nav-input') as HTMLInputElement;
    expect(input.getAttribute('placeholder')).toBe('如 E:\\agent-evolution');
    const listId = input.getAttribute('list');
    expect(listId).not.toBeNull();
    const options = [...container.querySelectorAll('datalist option')].map((o) => o.getAttribute('value'));
    expect(options).toEqual(['D:\\agent-evolution', 'D:\\notes']);

    const chips = [...container.querySelectorAll('.nav-workspace-chip')] as HTMLButtonElement[];
    expect(chips.map((chip) => chip.textContent)).toEqual(['agent-evolution', 'notes']);
    expect(chips.map((chip) => chip.getAttribute('title'))).toEqual(['D:\\agent-evolution', 'D:\\notes']);
    expect(chips.map((chip) => chip.getAttribute('aria-label'))).toEqual(['D:\\agent-evolution', 'D:\\notes']);
    const first = chips[0];
    const second = chips[1];
    if (first === undefined || second === undefined) throw new Error('missing workspace chips');
    interact(() => second.click());
    expect(input.value).toBe('D:\\notes');
    expect(second.getAttribute('aria-pressed')).toBe('true');
    expect(first.getAttribute('aria-pressed')).toBe('false');
  });

  it('explains a non-empty relative workspace instead of only disabling the button', () => {
    live = mount(<NewSessionPage {...props()} />);
    const { container } = live;
    const input = container.querySelector('.nav-input') as HTMLInputElement;
    typeInto(input, 'agent-evolution');
    const button = container.querySelector('.nav-create') as HTMLButtonElement;
    expect(button.disabled).toBe(true);
    expect(input.getAttribute('aria-invalid')).toBe('true');
    expect(container.querySelector('.nav-form-hint')?.textContent).toBe('必须是已存在的绝对路径，例如 D:\\agent-evolution');
  });

  it('says the server has no packs instead of faking a create button', () => {
    const requests: CreateRequest[] = [];
    live = mount(<NewSessionPage {...props({ packs: [], onCreate: (req) => requests.push(req) })} />);
    const { container } = live;
    expect(container.textContent).toContain('这个服务器没有提供工作台能力包');
    expect(container.querySelector('.nav-create')).toBeNull();
    expect(requests).toEqual([]);
  });

  it('disables the button while creating and while the workspace is empty', () => {
    live = mount(<NewSessionPage {...props({ creating: true })} />);
    const { container } = live;
    const creating = container.querySelector('.nav-create') as HTMLButtonElement;
    expect(creating.disabled).toBe(true);
    expect(creating.textContent).toContain('正在创建');
    live.unmount();

    live = mount(<NewSessionPage {...props()} />);
    const idle = live.container.querySelector('.nav-create') as HTMLButtonElement;
    expect(idle.disabled).toBe(true);
    expect(idle.textContent).toBe('创建会话');
  });

  it('shows createError verbatim', () => {
    live = mount(<NewSessionPage {...props({ createError: 'invalid_request: 工作区不存在' })} />);
    const alert = live.container.querySelector('.nav-create-error');
    expect(alert?.getAttribute('role')).toBe('alert');
    expect(alert?.textContent).toBe('invalid_request: 工作区不存在');
  });

  it('shows the catalog error with a retry that reaches onRetry', () => {
    let retries = 0;
    live = mount(
      <NewSessionPage
        {...props({
          packs: [],
          error: 'workbench_read_failed: 目录不存在',
          onRetry: () => {
            retries += 1;
          },
        })}
      />,
    );
    const { container } = live;
    expect(container.textContent).toContain('workbench_read_failed: 目录不存在');
    // An error is not an empty catalog: that sentence would be a different claim.
    expect(container.textContent).not.toContain('这个服务器没有提供工作台能力包');
    interact(() => (container.querySelector('.nav-retry') as HTMLElement).click());
    expect(retries).toBe(1);
  });

  it('sends the approval mode the server exposed and the user picked', () => {
    const requests: CreateRequest[] = [];
    live = mount(<NewSessionPage {...props({ onCreate: (req) => requests.push(req) })} />);
    const { container } = live;

    expect(container.querySelector('[data-approve="web"]')?.getAttribute('aria-pressed')).toBe('true');
    typeInto(container.querySelector('#nav-workspace-input') as HTMLInputElement, 'D:\\agent-evolution');
    interact(() => (container.querySelector('[data-approve="always"]') as HTMLElement).click());
    expect(container.querySelector('[data-approve="always"]')?.getAttribute('aria-pressed')).toBe('true');
    interact(() => (container.querySelector('.nav-create') as HTMLElement).click());

    expect(requests).toEqual([
      { workspace: 'D:\\agent-evolution', workbench: 'general', model: '', approve: 'always' },
    ]);
  });

  it('does not draw an approval picker when the server exposed no choice', () => {
    live = mount(<NewSessionPage {...props({ approvals: [], defaultApprove: '' })} />);
    expect(live.container.querySelector('.nav-approval')).toBeNull();
  });

  it('canCreate refuses relative paths and a missing pack', () => {
    expect(canCreate({ pack: PACKS[0], workspace: 'agent-evolution', creating: false })).toBe(false);
    expect(canCreate({ pack: undefined, workspace: 'D:\\agent-evolution', creating: false })).toBe(false);
    expect(canCreate({ pack: PACKS[0], workspace: 'D:\\agent-evolution', creating: true })).toBe(false);
    expect(canCreate({ pack: PACKS[0], workspace: '/home/u/agent-evolution', creating: false })).toBe(true);
  });
});
