import { describe, expect, it, vi } from 'vitest';
import { DockStore, defaultDockForPack } from './dock';

describe('defaultDockForPack', () => {
  it('opens the declared dock when it is one of the tabs', () => {
    expect(defaultDockForPack({ dock: 'terminal', tabs: ['files', 'terminal'] })).toEqual({
      open: true,
      active: 'terminal',
      fullscreen: false,
    });
  });

  it('is closed when dock is none', () => {
    expect(defaultDockForPack({ dock: 'none', tabs: ['files'] })).toEqual({
      open: false,
      active: 'files',
      fullscreen: false,
    });
  });

  it('is closed when dock names a tab this workbench does not declare', () => {
    expect(defaultDockForPack({ dock: 'manuscript', tabs: ['files', 'terminal'] })).toEqual({
      open: false,
      active: 'files',
      fullscreen: false,
    });
  });

  it('treats an illegal dock value like none', () => {
    expect(defaultDockForPack({ dock: 'bogus', tabs: ['files', 'bogus'] })).toEqual({
      open: false,
      active: 'files',
      fullscreen: false,
    });
  });

  it('is pure: same input yields an equal but fresh object', () => {
    const a = defaultDockForPack({ dock: 'files', tabs: ['files'] });
    const b = defaultDockForPack({ dock: 'files', tabs: ['files'] });
    expect(a).not.toBe(b);
    expect(a).toEqual(b);
  });
});

describe('DockStore', () => {
  it('keeps per-session state and hands back an identity-stable snapshot', () => {
    const store = new DockStore();
    const first = store.getSnapshot('s1');
    expect(store.getSnapshot('s1')).toBe(first);

    store.setActive('s1', 'terminal');
    const second = store.getSnapshot('s1');
    expect(second).not.toBe(first);
    expect(second.active).toBe('terminal');

    // Another session is its own state.
    expect(store.getSnapshot('s2')).not.toBe(second);
  });

  it('keeps the same object when a setter is a no-op', () => {
    const store = new DockStore();
    store.setActive('s1', 'files');
    const first = store.getSnapshot('s1');
    store.setActive('s1', 'files');
    expect(store.getSnapshot('s1')).toBe(first);
  });

  it('notifies subscribers and stops after unsubscribe', () => {
    const store = new DockStore();
    const listener = vi.fn();
    const off = store.subscribe(listener);

    store.setOpen('s1', true);
    expect(listener).toHaveBeenCalledTimes(1);

    off();
    store.setOpen('s1', false);
    expect(listener).toHaveBeenCalledTimes(1);
  });

  it('applies the pack only the first time it sees a session', () => {
    const store = new DockStore();
    store.applyPack('s1', { dock: 'terminal', tabs: ['files', 'terminal'] });
    expect(store.getSnapshot('s1')).toEqual({ open: true, active: 'terminal', fullscreen: false });

    // A later pack for the same session must not move the user's view.
    store.applyPack('s1', { dock: 'files', tabs: ['files', 'terminal'] });
    expect(store.getSnapshot('s1').active).toBe('terminal');
  });

  it('never lets a pack overwrite a manual choice made first', () => {
    const store = new DockStore();
    store.setActive('s1', 'manuscript');
    store.applyPack('s1', { dock: 'terminal', tabs: ['files', 'terminal'] });
    expect(store.getSnapshot('s1').active).toBe('manuscript');
  });

  it('leaves other sessions untouched when one changes', () => {
    const store = new DockStore();
    store.applyPack('a', { dock: 'files', tabs: ['files'] });
    store.applyPack('b', { dock: 'terminal', tabs: ['terminal'] });
    store.setOpen('a', false);
    expect(store.getSnapshot('b')).toEqual({ open: true, active: 'terminal', fullscreen: false });
  });

  it('setFullscreen and setOpen record their fields independently', () => {
    const store = new DockStore();
    store.applyPack('s1', { dock: 'files', tabs: ['files'] });
    store.setFullscreen('s1', true);
    store.setOpen('s1', false);
    expect(store.getSnapshot('s1')).toEqual({ open: false, active: 'files', fullscreen: true });
  });
});
