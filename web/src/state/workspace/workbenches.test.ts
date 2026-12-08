// The store's three catalog states and its two guarded writes.
//
// The state that matters most is the one a naive store collapses: a catalog
// that failed to load is NOT a catalog with no packs. The new-session page
// draws 「这个服务器没有提供工作台能力包」 for the second and a retry for the
// first, so loaded has to stay false when the read threw.
import { describe, expect, it, vi } from 'vitest';
import { ApiError } from '../../api/core/client';
import type { CreateSessionResponse, SwitchWorkbenchResponse, WorkbenchInfo } from '../../api/core/types';
import type { CatalogOptions } from '../../api/workspace/workbenches';
import { WorkbenchesStore, failureMessage, type WorkbenchesApi } from './workbenches';

function info(slug: string): WorkbenchInfo {
  return {
    slug,
    name: slug,
    description: '',
    emoji: '',
    dock: 'none',
    tabs: ['files'],
    tools: ['*'],
    deny: [],
    skills: [],
    experts: [],
    builtin: true,
    path: 'workbenches/' + slug + '/WORKBENCH.md',
  };
}

const created: CreateSessionResponse = {
  session: {
    id: 's1',
    createdAt: 0,
    updatedAt: 0,
    status: 'idle',
    lastSeq: 1,
    turns: 0,
    workspace: 'D:/w',
    model: 'm1',
  },
  lastSeq: 1,
};

const switched: SwitchWorkbenchResponse = { sessionId: 's1', workbench: 'coding', from: 'general', seq: 4 };

function options(...packs: WorkbenchInfo[]): CatalogOptions {
  return { packs, approvals: [], defaultApprove: '' };
}

function api(overrides: Partial<WorkbenchesApi> = {}): WorkbenchesApi {
  return {
    catalogOptions: vi.fn(async () => options(info('general'), info('coding'))),
    createSession: vi.fn(async () => created),
    switchWorkbench: vi.fn(async () => switched),
    ...overrides,
  };
}

/** A promise the test resolves by hand, to hold a write in flight. */
function deferred<T>(): { promise: Promise<T>; resolve: (value: T) => void; reject: (error: unknown) => void } {
  let resolve: (value: T) => void = () => {};
  let reject: (error: unknown) => void = () => {};
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

describe('WorkbenchesStore — catalog', () => {
  it('start reads once, however many times it is called', async () => {
    const fake = api();
    const store = new WorkbenchesStore({ api: fake });
    store.start();
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().loaded).toBe(true));
    expect(fake.catalogOptions).toHaveBeenCalledTimes(1);
    expect(store.getSnapshot().packs.map((pack) => pack.slug)).toEqual(['general', 'coding']);
    expect(store.getSnapshot().loading).toBe(false);
  });

  it('a failed catalog keeps its message and does not claim to be empty', async () => {
    const fake = api({
      catalogOptions: vi.fn(async () => {
        throw new ApiError('bad_request', 'unknown workbench', 400, { known: ['general', 'coding'] });
      }),
    });
    const store = new WorkbenchesStore({ api: fake });
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().error).not.toBeNull());
    const state = store.getSnapshot();
    expect(state.loaded).toBe(false);
    expect(state.packs).toEqual([]);
    expect(state.error).toContain('general');
    expect(state.error).toContain('coding');
  });

  it('retries a connection reset instead of reporting the server has no packs', async () => {
    let attempt = 0;
    const fake = api({
      catalogOptions: vi.fn(async () => {
        attempt += 1;
        // The server closes the connection after every response, so a socket the
        // browser kept from the pool can be dead: fetch rejects with a TypeError,
        // not an ApiError. Those heal on a retry.
        if (attempt === 1) throw new TypeError('Failed to fetch');
        return options(info('general'));
      }),
    });
    const store = new WorkbenchesStore({ api: fake, retry: { delaysMs: [0], wait: () => Promise.resolve() } });
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().loaded).toBe(true));
    expect(fake.catalogOptions).toHaveBeenCalledTimes(2);
    expect(store.getSnapshot().error).toBeNull();
    expect(store.getSnapshot().packs.map((pack) => pack.slug)).toEqual(['general']);
  });

  it('does not retry an answer that will not change, such as a 401', async () => {
    const fake = api({
      catalogOptions: vi.fn(async () => {
        throw new ApiError('unauthorized', 'token rejected', 401);
      }),
    });
    let waited = 0;
    const store = new WorkbenchesStore({
      api: fake,
      retry: {
        delaysMs: [0, 0, 0],
        wait: () => {
          waited += 1;
          return Promise.resolve();
        },
      },
    });
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().error).not.toBeNull());
    expect(fake.catalogOptions).toHaveBeenCalledTimes(1);
    expect(waited).toBe(0);
    expect(store.getSnapshot().loaded).toBe(false);
  });

  it('refresh reads again and replaces the list', async () => {
    let answer = options(info('general'));
    const fake = api({ catalogOptions: vi.fn(async () => answer) });
    const store = new WorkbenchesStore({ api: fake });
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().loaded).toBe(true));
    answer = options(info('writing'));
    store.refresh();
    await vi.waitFor(() => expect(store.getSnapshot().packs[0]?.slug).toBe('writing'));
    expect(fake.catalogOptions).toHaveBeenCalledTimes(2);
  });

  it('bySlug answers from the list it loaded, and says null for a stranger', async () => {
    const store = new WorkbenchesStore({ api: api() });
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().loaded).toBe(true));
    expect(store.bySlug('coding')?.name).toBe('coding');
    expect(store.bySlug('nope')).toBeNull();
  });

  it('publishes a new snapshot identity on every change', async () => {
    const store = new WorkbenchesStore({ api: api() });
    const before = store.getSnapshot();
    const seen: number[] = [];
    const off = store.subscribe(() => seen.push(store.getSnapshot().version));
    store.start();
    await vi.waitFor(() => expect(store.getSnapshot().loaded).toBe(true));
    off();
    expect(store.getSnapshot()).not.toBe(before);
    expect(seen.length).toBeGreaterThan(1);
    expect(seen[seen.length - 1]).toBe(store.getSnapshot().version);
  });
});

describe('WorkbenchesStore — create', () => {
  it('returns the answer so the caller can navigate, and clears creating', async () => {
    const store = new WorkbenchesStore({ api: api() });
    const answer = await store.create({ workspace: 'D:/w', workbench: 'coding' });
    expect(answer?.session.id).toBe('s1');
    expect(store.getSnapshot().creating).toBe(false);
    expect(store.getSnapshot().createError).toBeNull();
  });

  it('a second click while one is in flight sends nothing', async () => {
    const gate = deferred<CreateSessionResponse | null>();
    const fake = api({ createSession: vi.fn(() => gate.promise) });
    const store = new WorkbenchesStore({ api: fake });
    const first = store.create({ workspace: 'D:/w' });
    expect(store.getSnapshot().creating).toBe(true);
    const second = await store.create({ workspace: 'D:/w' });
    expect(second).toBeNull();
    expect(fake.createSession).toHaveBeenCalledTimes(1);
    gate.resolve(created);
    expect((await first)?.session.id).toBe('s1');
    expect(store.getSnapshot().creating).toBe(false);
  });

  it('keeps the slugs the server said it offers', async () => {
    const fake = api({
      createSession: vi.fn(async () => {
        throw new ApiError('bad_request', 'unknown workbench', 400, { known: ['general'] });
      }),
    });
    const store = new WorkbenchesStore({ api: fake });
    expect(await store.create({ workspace: 'D:/w', workbench: 'nope' })).toBeNull();
    expect(store.getSnapshot().createError).toContain('general');
    expect(store.getSnapshot().creating).toBe(false);
  });

  it('an answer with no session id is a reason, not a navigation', async () => {
    const store = new WorkbenchesStore({ api: api({ createSession: vi.fn(async () => null) }) });
    expect(await store.create({ workspace: 'D:/w' })).toBeNull();
    expect(store.getSnapshot().createError).not.toBeNull();
  });
});

describe('WorkbenchesStore — switch', () => {
  it('records the accepted row, including its seq', async () => {
    const store = new WorkbenchesStore({ api: api() });
    const answer = await store.switchTo('s1', 'coding');
    expect(answer?.seq).toBe(4);
    expect(store.getSnapshot().lastSwitch).toEqual(switched);
    expect(store.getSnapshot().switching).toBe(false);
    expect(store.getSnapshot().switchError).toBeNull();
  });

  it('a running turn keeps the reason the server gave', async () => {
    const fake = api({
      switchWorkbench: vi.fn(async () => {
        throw new ApiError('conflict', 'a turn is running; it keeps the tools and the prompt it started with', 409, { turn: 1 });
      }),
    });
    const store = new WorkbenchesStore({ api: fake });
    expect(await store.switchTo('s1', 'writing')).toBeNull();
    const state = store.getSnapshot();
    expect(state.switchError).toContain('a turn is running');
    expect(state.switching).toBe(false);
    expect(state.lastSwitch).toBeNull();
  });

  it('a second click while one is in flight sends nothing', async () => {
    const gate = deferred<SwitchWorkbenchResponse | null>();
    const fake = api({ switchWorkbench: vi.fn(() => gate.promise) });
    const store = new WorkbenchesStore({ api: fake });
    const first = store.switchTo('s1', 'coding');
    expect(await store.switchTo('s1', 'writing')).toBeNull();
    expect(fake.switchWorkbench).toHaveBeenCalledTimes(1);
    gate.resolve(switched);
    await first;
    expect(store.getSnapshot().switching).toBe(false);
  });
});

describe('failureMessage', () => {
  it('appends the known slugs only when the server sent a list', () => {
    expect(failureMessage(new ApiError('bad_request', 'unknown workbench', 400, { known: ['general'] }))).toBe(
      'unknown workbench（这个服务器提供：general）',
    );
    expect(failureMessage(new ApiError('conflict', 'busy', 409))).toBe('busy');
    expect(failureMessage(new Error('offline'))).toBe('offline');
  });
});
