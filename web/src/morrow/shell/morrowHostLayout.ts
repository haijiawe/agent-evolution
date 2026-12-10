// 可停靠工作台的纯布局层（React 宿主壳）。
//
// 这一层刻意不 import React、不碰 DOM，也不认识任何面板内容：它只回答
// 「哪块面板在哪个 dock、当前显示哪一页、下一次拖拽/开关之后布局是什么」。
// MorrowHostShell 只负责把这份状态画出来；以后换到生产 AppFrame，也可以
// 复用同一个状态机。
//
// v1 的边界：左栏会话与中列对话是固定轨道，只有右栏与底栏是可停靠的。
// 这和 Godot 的中央视口一样：编辑器可以重排，但视口本身不跟着跑。

export type HostDock = 'right' | 'bottom';

export type HostPanelId =
  | 'files'
  | 'plan'
  | 'details'
  | 'git'
  | 'projects'
  | 'search'
  | 'presents'
  | 'todos'
  | 'progress'
  | 'checkpoints'
  | 'memory'
  | 'schedules'
  | 'boards'
  | 'skills'
  | 'goal'
  | 'find'
  | 'superagent'
  | 'terminal';

export type HostPreset = 'mission' | 'focus' | 'inspect' | 'debug';

export interface HostPanelMeta {
  id: HostPanelId;
  /** i18n key; the shell translates it at render time. */
  labelKey: string;
  glyph: string;
  defaultDock: HostDock;
  /** Pinned panels are not draggable in v1 (files and conversation own state). */
  pinned?: boolean;
}

/** The panel registry. Order is the menu order, not the dock order. */
export const HOST_PANELS: readonly HostPanelMeta[] = [
  { id: 'files', labelKey: 'morrow.host.files', glyph: '▤', defaultDock: 'right' },
  { id: 'plan', labelKey: 'morrow.host.plan', glyph: '☰', defaultDock: 'right' },
  { id: 'details', labelKey: 'morrow.host.details', glyph: '◎', defaultDock: 'right' },
  { id: 'git', labelKey: 'morrow.git.title', glyph: '◆', defaultDock: 'right' },
  { id: 'projects', labelKey: 'morrow.projects.title', glyph: '▤', defaultDock: 'right' },
  { id: 'search', labelKey: 'morrow.search.title', glyph: '⌕', defaultDock: 'right' },
  { id: 'presents', labelKey: 'morrow.presents.title', glyph: '◈', defaultDock: 'right' },
  { id: 'todos', labelKey: 'morrow.todos.title', glyph: '☑', defaultDock: 'right' },
  { id: 'progress', labelKey: 'morrow.progress.title', glyph: '◔', defaultDock: 'right' },
  { id: 'checkpoints', labelKey: 'morrow.checkpoints.title', glyph: '⚑', defaultDock: 'right' },
  { id: 'memory', labelKey: 'morrow.memory.title', glyph: '◎', defaultDock: 'right' },
  { id: 'schedules', labelKey: 'morrow.schedules.title', glyph: '◷', defaultDock: 'right' },
  { id: 'boards', labelKey: 'morrow.boards.title', glyph: '▦', defaultDock: 'right' },
  { id: 'skills', labelKey: 'morrow.skills.title', glyph: '✦', defaultDock: 'right' },
  { id: 'goal', labelKey: 'morrow.goal.title', glyph: '◎', defaultDock: 'right' },
  { id: 'find', labelKey: 'morrow.find.title', glyph: '⌕', defaultDock: 'right' },
  { id: 'superagent', labelKey: 'morrow.nav.superagent', glyph: '✧', defaultDock: 'right' },
  { id: 'terminal', labelKey: 'morrow.terminal.title', glyph: '❯', defaultDock: 'bottom' },
];

export const HOST_PANEL_IDS: readonly HostPanelId[] = HOST_PANELS.map((panel) => panel.id);

const PANEL_BY_ID = new Map<HostPanelId, HostPanelMeta>(HOST_PANELS.map((panel) => [panel.id, panel]));

export function hostPanelMeta(id: HostPanelId): HostPanelMeta {
  const meta = PANEL_BY_ID.get(id);
  if (meta === undefined) throw new Error(`unknown host panel: ${id}`);
  return meta;
}

export interface HostSizes {
  left: number;
  right: number;
  bottom: number;
}

export interface HostLayoutState {
  right: HostPanelId[];
  bottom: HostPanelId[];
  activeRight: HostPanelId | null;
  activeBottom: HostPanelId | null;
  rightOpen: boolean;
  bottomOpen: boolean;
  preset: HostPreset | 'custom';
  sizes: HostSizes;
}

/**
 * 宿主暴露给页面脚本/agent 的命令面。它只调用纯布局函数，不碰 DOM；
 * 以后换成 command bus 时，这组方法名可以原样保留。
 */
export interface WorkspaceHostApi {
  getState(): HostLayoutState;
  panels(): readonly HostPanelMeta[];
  applyPreset(preset: HostPreset): void;
  openPanel(id: HostPanelId, dock?: HostDock): void;
  closePanel(id: HostPanelId): void;
  movePanel(id: HostPanelId, dock: HostDock, before?: HostPanelId | null): void;
  setSizes(sizes: Partial<HostSizes>): void;
  reset(): void;
}

export const HOST_STORAGE_KEY = 'agent-evolution.morrow.host.v1';
const HOST_STORAGE_VERSION = 1;

export const HOST_SIZE_LIMITS = {
  left: { min: 220, max: 340 },
  right: { min: 300, max: 600 },
  bottom: { min: 150, max: 360 },
} as const;

export const HOST_DEFAULT_SIZES: HostSizes = { left: 248, right: 420, bottom: 190 };

export const HOST_PRESETS: Record<HostPreset, {
  right: readonly HostPanelId[];
  bottom: readonly HostPanelId[];
  activeRight: HostPanelId | null;
  activeBottom: HostPanelId | null;
}> = {
  mission: {
    right: ['git', 'files', 'presents'],
    bottom: ['terminal'],
    activeRight: 'git',
    activeBottom: 'terminal',
  },
  focus: {
    right: [],
    bottom: [],
    activeRight: null,
    activeBottom: null,
  },
  inspect: {
    right: ['files', 'search', 'git'],
    bottom: [],
    activeRight: 'files',
    activeBottom: null,
  },
  debug: {
    right: ['progress', 'checkpoints', 'todos'],
    bottom: ['terminal'],
    activeRight: 'progress',
    activeBottom: 'terminal',
  },
};

export const HOST_PRESET_ORDER: readonly HostPreset[] = ['mission', 'focus', 'inspect', 'debug'];

export const HOST_PRESET_LABEL_KEYS: Record<HostPreset, string> = {
  mission: 'morrow.host.mission',
  focus: 'morrow.host.focus',
  inspect: 'morrow.host.inspect',
  debug: 'morrow.host.debug',
};

export function clampHostSize(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, Math.round(value)));
}

function clampSizes(sizes: Partial<HostSizes> | undefined): HostSizes {
  return {
    left: clampHostSize(
      sizes?.left ?? HOST_DEFAULT_SIZES.left,
      HOST_SIZE_LIMITS.left.min,
      HOST_SIZE_LIMITS.left.max,
    ),
    right: clampHostSize(
      sizes?.right ?? HOST_DEFAULT_SIZES.right,
      HOST_SIZE_LIMITS.right.min,
      HOST_SIZE_LIMITS.right.max,
    ),
    bottom: clampHostSize(
      sizes?.bottom ?? HOST_DEFAULT_SIZES.bottom,
      HOST_SIZE_LIMITS.bottom.min,
      HOST_SIZE_LIMITS.bottom.max,
    ),
  };
}

export function defaultHostLayout(): HostLayoutState {
  const preset = HOST_PRESETS.mission;
  return {
    right: [...preset.right],
    bottom: [...preset.bottom],
    activeRight: preset.activeRight,
    activeBottom: preset.activeBottom,
    rightOpen: true,
    bottomOpen: true,
    preset: 'mission',
    sizes: { ...HOST_DEFAULT_SIZES },
  };
}

function dedupeKnown(ids: readonly unknown[]): HostPanelId[] {
  const out: HostPanelId[] = [];
  for (const value of ids) {
    if (typeof value !== 'string') continue;
    if (!(HOST_PANEL_IDS as readonly string[]).includes(value)) continue;
    const id = value as HostPanelId;
    if (!out.includes(id)) out.push(id);
  }
  return out;
}

function knownOrNull(value: unknown): HostPanelId | null {
  return typeof value === 'string' && (HOST_PANEL_IDS as readonly string[]).includes(value)
    ? (value as HostPanelId)
    : null;
}

/**
 * Read a saved layout. Unknown panel ids are dropped rather than rendered as an
 * empty tab; a corrupt shell is worse than a lossy one. Version mismatch and
 * malformed JSON both fall back to Mission.
 */
export function normalizeHostLayout(raw: unknown): HostLayoutState {
  if (typeof raw !== 'object' || raw === null) return defaultHostLayout();
  const record = raw as Record<string, unknown>;
  if (record['v'] !== HOST_STORAGE_VERSION) return defaultHostLayout();
  const right = dedupeKnown(Array.isArray(record['right']) ? record['right'] : []);
  const bottom = dedupeKnown(Array.isArray(record['bottom']) ? record['bottom'] : []);
  // A panel cannot be in both docks; right wins because it is the older dock.
  for (const id of right) {
    const index = bottom.indexOf(id);
    if (index >= 0) bottom.splice(index, 1);
  }
  const activeRightCandidate = knownOrNull(record['activeRight']);
  const activeBottomCandidate = knownOrNull(record['activeBottom']);
  const activeRight =
    activeRightCandidate !== null && right.includes(activeRightCandidate)
      ? activeRightCandidate
      : (right[0] ?? null);
  const activeBottom =
    activeBottomCandidate !== null && bottom.includes(activeBottomCandidate)
      ? activeBottomCandidate
      : (bottom[0] ?? null);
  const preset = HOST_PRESET_ORDER.includes(record['preset'] as HostPreset)
    ? (record['preset'] as HostPreset)
    : 'custom';
  return {
    right,
    bottom,
    activeRight,
    activeBottom,
    rightOpen: record['rightOpen'] === true && right.length > 0,
    bottomOpen: record['bottomOpen'] === true && bottom.length > 0,
    preset,
    sizes: clampSizes(
      typeof record['sizes'] === 'object' && record['sizes'] !== null
        ? (record['sizes'] as Partial<HostSizes>)
        : undefined,
    ),
  };
}

export function serializeHostLayout(state: HostLayoutState): string {
  return JSON.stringify({ v: HOST_STORAGE_VERSION, ...state });
}

export function loadHostLayout(storage: Pick<Storage, 'getItem'> | null): HostLayoutState {
  if (storage === null) return defaultHostLayout();
  try {
    const raw = storage.getItem(HOST_STORAGE_KEY);
    if (raw === null || raw === '') return defaultHostLayout();
    return normalizeHostLayout(JSON.parse(raw) as unknown);
  } catch {
    return defaultHostLayout();
  }
}

export function saveHostLayout(storage: Pick<Storage, 'setItem'> | null, state: HostLayoutState): void {
  if (storage === null) return;
  try {
    storage.setItem(HOST_STORAGE_KEY, serializeHostLayout(state));
  } catch {
    // Storage is an enhancement; the in-memory layout still works.
  }
}

export function applyHostPreset(state: HostLayoutState, preset: HostPreset): HostLayoutState {
  const chosen = HOST_PRESETS[preset];
  return {
    ...state,
    right: [...chosen.right],
    bottom: [...chosen.bottom],
    activeRight: chosen.activeRight,
    activeBottom: chosen.activeBottom,
    rightOpen: chosen.right.length > 0,
    bottomOpen: chosen.bottom.length > 0,
    preset,
  };
}

function removeFrom(state: HostLayoutState, id: HostPanelId): HostLayoutState {
  return {
    ...state,
    right: state.right.filter((panel) => panel !== id),
    bottom: state.bottom.filter((panel) => panel !== id),
  };
}

/**
 * Open a panel in its default dock, or activate it where it already lives.
 * Opening a panel never duplicates it: the id is removed from both docks first.
 */
export function openHostPanel(state: HostLayoutState, id: HostPanelId): HostLayoutState {
  const meta = hostPanelMeta(id);
  const alreadyRight = state.right.includes(id);
  const alreadyBottom = state.bottom.includes(id);
  const dock: HostDock = alreadyRight ? 'right' : alreadyBottom ? 'bottom' : meta.defaultDock;
  const next = removeFrom(state, id);
  if (dock === 'right') {
    next.right = [...next.right, id];
    next.activeRight = id;
    next.rightOpen = true;
  } else {
    next.bottom = [...next.bottom, id];
    next.activeBottom = id;
    next.bottomOpen = true;
  }
  return { ...next, preset: 'custom' };
}

export function closeHostPanel(state: HostLayoutState, id: HostPanelId): HostLayoutState {
  const next = removeFrom(state, id);
  const activeRight = next.activeRight === id ? (next.right[0] ?? null) : next.activeRight;
  const activeBottom = next.activeBottom === id ? (next.bottom[0] ?? null) : next.activeBottom;
  return {
    ...next,
    activeRight,
    activeBottom,
    rightOpen: next.rightOpen && next.right.length > 0,
    bottomOpen: next.bottomOpen && next.bottom.length > 0,
    preset: 'custom',
  };
}

/** Move a panel to a dock, optionally before another tab. */
export function moveHostPanel(
  state: HostLayoutState,
  id: HostPanelId,
  dock: HostDock,
  before?: HostPanelId | null,
): HostLayoutState {
  const sourceRight = state.right.filter((panel) => panel !== id);
  const sourceBottom = state.bottom.filter((panel) => panel !== id);
  const target = dock === 'right' ? [...sourceRight] : [...sourceBottom];
  const beforeIndex = before === undefined || before === null ? -1 : target.indexOf(before);
  if (beforeIndex >= 0) target.splice(beforeIndex, 0, id);
  else target.push(id);
  const base: HostLayoutState = {
    ...state,
    right: dock === 'right' ? target : sourceRight,
    bottom: dock === 'bottom' ? target : sourceBottom,
    activeRight: dock === 'right' ? id : state.activeRight,
    activeBottom: dock === 'bottom' ? id : state.activeBottom,
    rightOpen: dock === 'right' ? true : state.rightOpen && sourceRight.length > 0,
    bottomOpen: dock === 'bottom' ? true : state.bottomOpen && sourceBottom.length > 0,
    preset: 'custom',
  };
  return base;
}

export function setHostDockOpen(state: HostLayoutState, dock: HostDock, open: boolean): HostLayoutState {
  if (open && (dock === 'right' ? state.right.length === 0 : state.bottom.length === 0)) {
    return openHostPanel(state, dock === 'right' ? 'git' : 'terminal');
  }
  return {
    ...state,
    rightOpen: dock === 'right' ? open : state.rightOpen,
    bottomOpen: dock === 'bottom' ? open : state.bottomOpen,
    preset: state.preset,
  };
}

export function setHostSizes(state: HostLayoutState, sizes: Partial<HostSizes>): HostLayoutState {
  return { ...state, sizes: clampSizes({ ...state.sizes, ...sizes }) };
}

export function setHostActive(state: HostLayoutState, dock: HostDock, id: HostPanelId): HostLayoutState {
  if (dock === 'right' && state.right.includes(id)) return { ...state, activeRight: id };
  if (dock === 'bottom' && state.bottom.includes(id)) return { ...state, activeBottom: id };
  return openHostPanel(state, id);
}
