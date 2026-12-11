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
  it('starts in General with a clean conversation and no docks', () => {
    const layout = defaultHostLayout();
    expect(layout.preset).toBe('general');
    expect(layout.right).toEqual([]);
    expect(layout.bottom).toEqual([]);
    expect(layout.activeRight).toBeNull();
    expect(layout.activeBottom).toBeNull();
    expect(layout.rightOpen).toBe(false);
    expect(layout.bottomOpen).toBe(false);
    expect(layout.sizes).toEqual(HOST_DEFAULT_SIZES);
  });

  it('keeps the panel ids a closed set', () => {
    expect(new Set(HOST_PANEL_IDS).size).toBe(HOST_PANEL_IDS.length);
    expect(HOST_PANEL_IDS).toEqual([
      'files',
      'team',
      'plan',
      'git',
      'search',
      'checkpoints',
      'preview',
      'presents',
      'terminal',
    ]);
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
    const closed = closeHostPanel(state({ right: ['files', 'git'], activeRight: 'files', rightOpen: true }), 'files');
    expect(closed.activeRight).toBe('git');
    expect(closed.rightOpen).toBe(true);
    const only = state({ right: ['checkpoints'], activeRight: 'checkpoints' });
    const empty = closeHostPanel(only, 'checkpoints');
    expect(empty.right).toEqual([]);
    expect(empty.activeRight).toBeNull();
    expect(empty.rightOpen).toBe(false);
  });

  it('moves a panel across docks without leaving a duplicate', () => {
    const moved = moveHostPanel(state({ right: ['files', 'git'], activeRight: 'files', rightOpen: true, bottom: ['terminal'], activeBottom: 'terminal', bottomOpen: true }), 'git', 'bottom', 'terminal');
    expect(moved.right).not.toContain('git');
    expect(moved.bottom).toEqual(['git', 'terminal']);
    expect(moved.activeBottom).toBe('git');
    expect(moved.rightOpen).toBe(true);
  });

  it('moves a panel before a named tab inside one dock', () => {
    const moved = moveHostPanel(state({ right: ['files', 'git'], activeRight: 'files' }), 'git', 'right', 'files');
    expect(moved.right).toEqual(['git', 'files']);
    expect(moved.activeRight).toBe('git');
  });

  it('applies the three product presets as complete layouts', () => {
    const coding = applyHostPreset(state(), 'coding');
    expect(coding.right).toEqual(['files', 'git', 'preview']);
    expect(coding.bottom).toEqual(['terminal']);
    expect(coding.activeRight).toBe('files');
    expect(coding.activeBottom).toBe('terminal');
    expect(coding.rightOpen).toBe(true);
    expect(coding.bottomOpen).toBe(true);
    const team = applyHostPreset(coding, 'team');
    expect(team.right).toEqual(['team', 'presents', 'files', 'git']);
    expect(team.bottom).toEqual(['terminal']);
    expect(team.activeRight).toBe('team');
    expect(team.activeBottom).toBe('terminal');
    expect(team.rightOpen).toBe(true);
    expect(team.bottomOpen).toBe(true);
    const general = applyHostPreset(team, 'general');
    expect(general.right).toEqual([]);
    expect(general.bottom).toEqual([]);
    expect(general.rightOpen).toBe(false);
    expect(general.bottomOpen).toBe(false);
  });

  it('activates a panel only when it is already in that dock', () => {
    const layout = setHostActive(state({ right: ['git'], activeRight: 'git' }), 'right', 'git');
    expect(layout.activeRight).toBe('git');
    const opened = setHostActive(state(), 'right', 'search');
    expect(opened.right).toContain('search');
    expect(opened.activeRight).toBe('search');
  });

  it('clamps sizes and ignores malformed saved layouts', () => {
    const layout = setHostSizes(state(), { left: 9999, right: 10, bottom: 100 });
    expect(layout.sizes.left).toBe(340);
    expect(layout.sizes.right).toBe(300);
    expect(layout.sizes.bottom).toBe(150);
    expect(normalizeHostLayout(null).preset).toBe('general');
    expect(normalizeHostLayout({ v: 99, right: ['git'] }).preset).toBe('general');
  });

  it('uses the session workbench as the first-run fallback', () => {
    const storage = new MemoryStorage();
    const coding = loadHostLayout(storage, 'coding');
    expect(coding.preset).toBe('coding');
    expect(coding.right).toEqual(['files', 'git', 'preview']);
    expect(coding.bottom).toEqual(['terminal']);
    expect(coding.rightOpen).toBe(true);
    expect(coding.bottomOpen).toBe(true);
  });

  it('round-trips through storage and drops retired panel ids', () => {
    const storage = new MemoryStorage();
    const layout = applyHostPreset(state(), 'coding');
    saveHostLayout(storage, layout);
    expect(storage.getItem(HOST_STORAGE_KEY)).toBe(serializeHostLayout(layout));
    const loaded = loadHostLayout(storage);
    expect(loaded.right).toEqual(['files', 'git', 'preview']);
    expect(loaded.bottom).toEqual(['terminal']);
    expect(loaded.activeRight).toBe('files');
    expect(loaded.preset).toBe('coding');
    const dirty = normalizeHostLayout({
      v: 2,
      right: ['git', 'not-a-panel', 'git', 'presents'],
      bottom: ['git', 'terminal'],
      activeRight: 'not-a-panel',
      activeBottom: 'git',
      rightOpen: true,
      bottomOpen: true,
      preset: 'general',
      sizes: { left: 260, right: 380, bottom: 200 },
    });
    expect(dirty.right).toEqual(['git', 'presents']);
    expect(dirty.bottom).toEqual(['terminal']);
    expect(dirty.activeRight).toBe('git');
    expect(dirty.activeBottom).toBe('terminal');

    // A Coding layout saved before the preview panel existed gains the new tab;
    // a custom layout keeps exactly what the reader arranged.
    const oldCoding = normalizeHostLayout({
      v: 2,
      right: ['files', 'git'],
      bottom: ['terminal'],
      activeRight: 'files',
      activeBottom: 'terminal',
      rightOpen: true,
      bottomOpen: true,
      preset: 'coding',
      sizes: { left: 248, right: 420, bottom: 190 },
    });
    expect(oldCoding.right).toEqual(['files', 'git', 'preview']);
    const oldCustom = normalizeHostLayout({
      v: 2,
      right: ['files', 'git'],
      bottom: ['terminal'],
      activeRight: 'files',
      activeBottom: 'terminal',
      rightOpen: true,
      bottomOpen: true,
      preset: 'custom',
      sizes: { left: 248, right: 420, bottom: 190 },
    });
    expect(oldCustom.right).toEqual(['files', 'git']);
  });
});
