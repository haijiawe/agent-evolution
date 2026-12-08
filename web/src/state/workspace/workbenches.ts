// The catalog of capability packs, and the two writes that name one.
//
// Small and synchronous on purpose, like state/workspace/workbench.ts: a catalog arrives
// once and then stops, so this store publishes on every change with no timer or
// flush to reason about.
//
// It never invents a pack. A catalog that has not answered is loading; one that
// answered with nothing keeps packs: [] and loaded: true; a failure keeps its
// message and loaded: false. Those are three different states, and the views
// draw three different things — which is what keeps 「这个服务器没有提供工作台
// 能力包」 a statement about the server rather than about the network.
//
// Both writes are guarded against a double submission: a second click while one
// is in flight returns null without sending anything. A create is not deduplicated
// by the server (api.md 4.3 takes no Idempotency-Key), so two clicks would be two
// sessions; a switch is deduplicated by key, but the key is minted per call, so
// two clicks would be two rows.
import { ApiError, isTransientFailure } from '../../api/core/client';
import { catalogOptions, createSession, switchWorkbench } from '../../api/workspace/workbenches';
import type { CatalogOptions } from '../../api/workspace/workbenches';
import type {
  CreateSessionRequest,
  CreateSessionResponse,
  SwitchWorkbenchResponse,
  WorkbenchInfo,
} from '../../api/core/types';import { t as tx } from '../../i18n';


/** The three routes this store needs, injectable so tests need no server. */
export interface WorkbenchesApi {
  catalogOptions(): Promise<CatalogOptions>;
  createSession(request: CreateSessionRequest): Promise<CreateSessionResponse | null>;
  switchWorkbench(sessionId: string, slug: string): Promise<SwitchWorkbenchResponse | null>;
}

export const defaultWorkbenchesApi: WorkbenchesApi = { catalogOptions, createSession, switchWorkbench };

export interface WorkbenchesState {
  /** Bumped on every publish, so a subscriber can compare snapshots by identity. */
  version: number;
  packs: WorkbenchInfo[];
  /** Approval modes the server lets a new session choose; empty means no choice. */
  approvals: string[];
  /** The mode the server will use when a create omits `approve`. */
  defaultApprove: string;
  loading: boolean;
  /** An answer arrived and was readable. A failure leaves this false. */
  loaded: boolean;
  error: string | null;
  creating: boolean;
  createError: string | null;
  switching: boolean;
  switchError: string | null;
  /** The last switch the server accepted, including the seq of its row. */
  lastSwitch: SwitchWorkbenchResponse | null;
}

export interface RetryLadder {
  /** Waits between attempts. Its length is the number of retries allowed. */
  delaysMs?: readonly number[];
  /** Injected in tests so a ladder of three waits costs no real time. */
  wait?: (ms: number) => Promise<void>;
}

export interface WorkbenchesOptions {
  api?: WorkbenchesApi;
  retry?: RetryLadder;
}

/**
 * The message a view shows for a failure.
 *
 * An unknown pack is the one rejection a person can act on, and the server says
 * what it does offer in details.known. Dropping that list would leave the reader
 * with 「unknown workbench」 and no way to spell the next attempt, so it is
 * appended rather than summarised.
 */
export function failureMessage(error: unknown): string {
  if (error instanceof ApiError) {
    const known = error.details?.known;
    if (Array.isArray(known)) {
      const slugs = known.filter((entry): entry is string => typeof entry === 'string');
      if (slugs.length > 0) return error.message + tx("dyn.f5f6fcd707") + slugs.join('、') + '）';
    }
    return error.message;
  }
  return error instanceof Error ? error.message : String(error);
}

export class WorkbenchesStore {
  private readonly api: WorkbenchesApi;
  private readonly retry: RetryLadder;
  private readonly listeners = new Set<() => void>();
  private state: WorkbenchesState;
  private version = 0;
  private started = false;

  constructor(options: WorkbenchesOptions = {}) {
    this.api = options.api ?? defaultWorkbenchesApi;
    this.retry = options.retry ?? {};
    this.state = {
      version: 0,
      packs: [],
      approvals: [],
      defaultApprove: '',
      loading: false,
      loaded: false,
      error: null,
      creating: false,
      createError: null,
      switching: false,
      switchError: null,
      lastSwitch: null,
    };
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  getSnapshot = (): WorkbenchesState => this.state;

  /** Read the catalog once. A second call is a no-op, not a second request. */
  start(): void {
    if (this.started) return;
    this.started = true;
    void this.load();
  }

  /** Read it again, keeping whatever is on screen until the answer lands. */
  refresh(): void {
    void this.load();
  }

  bySlug(slug: string): WorkbenchInfo | null {
    return this.state.packs.find((pack) => pack.slug === slug) ?? null;
  }

  /**
   * Start a session. Returns the answer so the caller can navigate to its id,
   * or null when nothing was created — the reason is in createError.
   */
  async create(request: CreateSessionRequest): Promise<CreateSessionResponse | null> {
    if (this.state.creating) return null;
    this.publish({ creating: true, createError: null });
    try {
      const answer = await this.api.createSession(request);
      if (answer === null) {
        this.publish({ creating: false, createError: tx("dyn.8ad8fe040f") });
        return null;
      }
      this.publish({ creating: false });
      return answer;
    } catch (error) {
      this.publish({ creating: false, createError: failureMessage(error) });
      return null;
    }
  }

  /**
   * Change the pack of a live session. Returns the accepted row, or null with
   * the reason in switchError. A running turn is a 409 the server owns: the
   * message says the turn keeps the tools and the prompt it started with.
   */
  async switchTo(sessionId: string, slug: string): Promise<SwitchWorkbenchResponse | null> {
    if (this.state.switching) return null;
    this.publish({ switching: true, switchError: null });
    try {
      const answer = await this.api.switchWorkbench(sessionId, slug);
      if (answer === null) {
        this.publish({ switching: false, switchError: tx("dyn.e4a7b5a468") });
        return null;
      }
      this.publish({ switching: false, lastSwitch: answer });
      return answer;
    } catch (error) {
      this.publish({ switching: false, switchError: failureMessage(error) });
      return null;
    }
  }

  /**
   * One catalog read, with the ladder every other read in this tree uses.
   *
   * The server closes the connection after every response, so a fetch can reject
   * with a TypeError from a socket the browser picked out of the pool and found
   * already closed. Those heal on a retry; a 401 or a 404 does not, and retrying
   * one only delays the sentence the reader needs. Without this, one reset made
   * the new-session page claim the server had no packs — the exact lie loaded:
   * false exists to prevent.
   */
  private async attempt<T>(read: () => Promise<T>): Promise<T> {
    const delays = this.retry.delaysMs ?? [400, 1200, 3000];
    const wait = this.retry.wait ?? ((ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms)));
    for (let i = 0; ; i += 1) {
      try {
        return await read();
      } catch (error) {
        if (i >= delays.length || !isTransientFailure(error)) throw error;
        await wait(delays[i] ?? 0);
      }
    }
  }

  private async load(): Promise<void> {
    this.publish({ loading: true, error: null });
    try {
      const catalog = await this.attempt(() => this.api.catalogOptions());
      this.publish({
        packs: catalog.packs,
        approvals: catalog.approvals,
        defaultApprove: catalog.defaultApprove,
        loading: false,
        loaded: true,
      });
    } catch (error) {
      // loaded stays false: an unreadable catalog is not an empty one, and the
      // new-session page must not offer to create under a pack it never saw.
      this.publish({ loading: false, error: failureMessage(error) });
    }
  }

  private publish(change: Partial<WorkbenchesState>): void {
    this.version += 1;
    this.state = { ...this.state, ...change, version: this.version };
    for (const listener of this.listeners) listener();
  }
}
