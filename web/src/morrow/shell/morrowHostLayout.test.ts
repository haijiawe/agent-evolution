// 宿主布局是纯状态机：不挂 React、不碰 DOM，所以拖拽、预设、持久化都能在
// 这里直接测。面板内容是否渲染是另一层（浏览器验收），两件事不混。
import { describe, expect, it } from 'vitest';
import {
  HOST_DEFAULT_SIZES,
  HOST_PANEL_IDS,
  HOST_STORAGE_KEY,
  applyHostPreset,
  closeHostPanel,
  defaultHostLayout,
  loadHostLayout,
  moveHostPanel,
  normalizeHostLayout,
  openHostPanel,
  saveHostLayout,
  serializeHostLayout,
  setHostActive,
  setHostSizes,
  type HostLayoutState,
} from './morrowHostLayout';

function state(overrides: Partial<HostLayoutState> = {}): HostLayoutState {
  return { ...defaultHostLayout(), ...overrides };
}

class MemoryStorage {
  private readonly values = new Map<string, string>();

  getItem(key: string): string | null {
    return this.values.get(key) ?? null;
  }

  setItem(key: string, value: string): void {
    this.values.set(key, value);
  }
}

describe('morrowHostLayout', () => {
  it('starts in Mission with a real right dock and terminal below', () => {
    const layout = defaultHostLayout();
    expect(layout.preset).toBe('mission');
    expect(layout.right).toEqual(['git', 'files', 'presents']);
    expect(layout.bottom).toEqual(['terminal']);
    expect(layout.activeRight).toBe('git');
    expect(layout.activeBottom).toBe('terminal');
    expect(layout.rightOpen).toBe(true);
    expect(layout.bottomOpen).toBe(true);
    expect(layout.sizes).toEqual(HOST_DEFAULT_SIZES);
  });

  it('keeps the panel ids a closed set', () => {
    expect(new Set(HOST_PANEL_IDS).size).toBe(HOST_PANEL_IDS.length);
    expect(HOST_PANEL_IDS).toContain('terminal');
    expect(HOST_PANEL_IDS).toContain('git');
  });

  it('opens an unopened panel in its default dock instead of duplicating it', () => {
    const layout = openHostPanel(state(), 'terminal');
    expect(layout.bottom).toEqual(['terminal']);
    expect(layout.activeBottom).toBe('terminal');
    expect(layout.preset).toBe('custom');
  });

  it('opens a right panel once and only activates it the second time', () => {
    const first = openHostPanel(state(), 'search');
    expect(first.right.filter((id) => id === 'search')).toHaveLength(1);
    const second = openHostPanel(first, 'search');
    expect(second.right.filter((id) => id === 'search')).toHaveLength(1);
    expect(second.activeRight).toBe('search');
  });

  it('closing the active tab falls back to the next tab and closes an empty dock', () => {
    const closed = closeHostPanel(state(), 'git');
    expect(closed.activeRight).toBe('files');
    expect(closed.rightOpen).toBe(true);
    const only = state({ right: ['projects'], activeRight: 'projects' });
    const empty = closeHostPanel(only, 'projects');
    expect(empty.right).toEqual([]);
    expect(empty.activeRight).toBeNull();
    expect(empty.rightOpen).toBe(false);
  });

  it('moves a panel across docks without leaving a duplicate', () => {
    const moved = moveHostPanel(state(), 'git', 'bottom', 'terminal');
    expect(moved.right).not.toContain('git');
    expect(moved.bottom).toEqual(['git', 'terminal']);
    expect(moved.activeBottom).toBe('git');
    expect(moved.rightOpen).toBe(true);
  });

  it('moves a panel before a named tab inside one dock', () => {
    const moved = moveHostPanel(state(), 'presents', 'right', 'git');
    expect(moved.right).toEqual(['presents', 'git', 'files']);
    expect(moved.activeRight).toBe('presents');
  });

  it('applies presets as complete layouts, not incremental patches', () => {
    const focus = applyHostPreset(state(), 'focus');
    expect(focus.right).toEqual([]);
    expect(focus.bottom).toEqual([]);
    expect(focus.rightOpen).toBe(false);
    expect(focus.bottomOpen).toBe(false);
    const inspect = applyHostPreset(focus, 'inspect');
    expect(inspect.right).toEqual(['files', 'search', 'git']);
    expect(inspect.activeRight).toBe('files');
    expect(inspect.bottom).toEqual([]);
  });

  it('activates a panel only when it is already in that dock', () => {
    const layout = setHostActive(state(), 'right', 'git');
    expect(layout.activeRight).toBe('git');
    const opened = setHostActive(state(), 'right', 'memory');
    expect(opened.right).toContain('memory');
    expect(opened.activeRight).toBe('memory');
  });

  it('clamps sizes and ignores malformed saved layouts', () => {
    const layout = setHostSizes(state(), { left: 9999, right: 10, bottom: 100 });
    expect(layout.sizes.left).toBe(340);
    expect(layout.sizes.right).toBe(300);
    expect(layout.sizes.bottom).toBe(150);
    expect(normalizeHostLayout(null).preset).toBe('mission');
    expect(normalizeHostLayout({ v: 99, right: ['git'] }).preset).toBe('mission');
  });

  it('round-trips through storage and drops unknown panel ids', () => {
    const storage = new MemoryStorage();
    const layout = moveHostPanel(state(), 'terminal', 'right', 'git');
    saveHostLayout(storage, layout);
    expect(storage.getItem(HOST_STORAGE_KEY)).toBe(serializeHostLayout(layout));
    const loaded = loadHostLayout(storage);
    expect(loaded.right).toEqual(['terminal', 'git', 'files', 'presents']);
    expect(loaded.bottom).toEqual([]);
    expect(loaded.activeRight).toBe('terminal');
    expect(loaded.preset).toBe('custom');
    const dirty = normalizeHostLayout({
      v: 1,
      right: ['git', 'not-a-panel', 'git'],
      bottom: ['git'],
      activeRight: 'not-a-panel',
      activeBottom: 'git',
      rightOpen: true,
      bottomOpen: true,
      preset: 'focus',
      sizes: { left: 260, right: 380, bottom: 200 },
    });
    expect(dirty.right).toEqual(['git']);
    expect(dirty.bottom).toEqual([]);
    expect(dirty.activeRight).toBe('git');
    expect(dirty.activeBottom).toBeNull();
  });
});
