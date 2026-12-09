// 界面偏好里与主题无关的那一半：过程可见性。
//
// 为什么单独一个 store 而不是塞进 theme.ts：主题落 DOM（html.dataset.theme 与三个字号变量），
// 这一份不落 DOM，它决定转录画多少行。两件事的读者不同、生效方式不同，混在一起会让
// 「改字号」和「改过程可见性」互相触发对方的订阅者。
//
// 持久化在 localStorage 的 'agent-evolution.ui-preferences' 键下（JSON）。读不到合法值就回落默认，
// 永不抛错：一份坏掉的偏好不该让界面打不开。

/** 过程可见性三档。brief 只留对话，standard 留对话与工具卡，verbose 全摊开。 */
export type ProcessDetail = 'brief' | 'standard' | 'verbose';

export const PROCESS_DETAILS: readonly ProcessDetail[] = ['brief', 'standard', 'verbose'];

/** 默认档：对话正文 + 工具卡 + 轮结束页脚，过程行收起来。 */
export const DEFAULT_PROCESS: ProcessDetail = 'standard';

/**
 * 从执行图跳到聊天某一行的最小可见档位。
 *
 * brief 根本不渲染工具行，直接跳只能落到回合头；既然读者明确要求看这一行，
 * 就把档位抬到 standard，standard 与 verbose 原样保留。
 */
export function detailForJump(current: ProcessDetail): ProcessDetail {
  return current === 'brief' ? 'standard' : current;
}

/** localStorage 里承载这份偏好的键。 */
export const PREFERENCES_STORAGE_KEY = 'agent-evolution.ui-preferences';

export interface PreferencesState {
  readonly process: ProcessDetail;
}

export interface PreferencesStore {
  subscribe(listener: () => void): () => void;
  /** 身份稳定：没变过就是同一个对象，useSyncExternalStore 才不会无限重渲染。 */
  getSnapshot(): PreferencesState;
  setProcess(detail: ProcessDetail): void;
  reset(): void;
}

const DEFAULT_STATE: PreferencesState = { process: DEFAULT_PROCESS };

/** 把任意值收敛成合法的档位；认不出来就是默认档，不猜。 */
export function normalizeProcess(value: unknown): ProcessDetail {
  return PROCESS_DETAILS.includes(value as ProcessDetail) ? (value as ProcessDetail) : DEFAULT_PROCESS;
}

function resolveStorage(storage?: Storage | null): Storage | null {
  if (storage !== undefined) return storage;
  try {
    return typeof localStorage === 'undefined' ? null : localStorage;
  } catch {
    return null;
  }
}

export function loadPreferences(storage?: Storage | null): PreferencesState {
  const backend = resolveStorage(storage);
  if (backend === null) return DEFAULT_STATE;
  try {
    const text = backend.getItem(PREFERENCES_STORAGE_KEY);
    if (text === null || text === '') return DEFAULT_STATE;
    const parsed: unknown = JSON.parse(text);
    if (typeof parsed !== 'object' || parsed === null) return DEFAULT_STATE;
    const record = parsed as Record<string, unknown>;
    return { process: normalizeProcess(record.process) };
  } catch {
    return DEFAULT_STATE;
  }
}

export function savePreferences(state: PreferencesState, storage?: Storage | null): void {
  const backend = resolveStorage(storage);
  if (backend === null) return;
  try {
    backend.setItem(PREFERENCES_STORAGE_KEY, JSON.stringify({ process: state.process }));
  } catch {
    // 存不进去（隐私模式、配额）不影响这次会话里的选择。
  }
}

export function createPreferencesStore(storage?: Storage | null): PreferencesStore {
  const backend = resolveStorage(storage);
  let state = loadPreferences(backend);
  const listeners = new Set<() => void>();
  const publish = (next: PreferencesState): void => {
    if (next.process === state.process) return;
    state = next;
    savePreferences(state, backend);
    for (const listener of listeners) listener();
  };
  return {
    subscribe(listener: () => void): () => void {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    getSnapshot: (): PreferencesState => state,
    setProcess(detail: ProcessDetail): void {
      publish({ process: normalizeProcess(detail) });
    },
    reset(): void {
      publish({ ...DEFAULT_STATE });
    },
  };
}

let singleton: PreferencesStore | null = null;

/**
 * 全界面共用的那一份。设置页写它，转录读它。
 *
 * 两个 createPreferencesStore 实例会互相覆盖：设置页改完档，另一个实例还拿着旧快照，
 * 下一次它自己发布时就把用户刚做的选择盖回去了。所以这里只允许有一个。
 */
export function preferencesStore(): PreferencesStore {
  singleton ??= createPreferencesStore();
  return singleton;
}
