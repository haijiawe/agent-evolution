import { describe, expect, it } from 'vitest';
import {
  CENTER_MIN,
  RIGHTBAR_DEFAULT_RATIO,
  RIGHTBAR_MAX_RATIO,
  RIGHTBAR_MIN,
  SIDEBAR_AUTO_COLLAPSE,
  SIDEBAR_COLLAPSED,
  SIDEBAR_DEFAULT,
  SIDEBAR_DRAWER_BREAKPOINT,
  SIDEBAR_MAX,
  SIDEBAR_MIN,
  clampWidth,
  computeColumns,
} from './columns';

describe('columns constants', () => {
  it('pins the contract values', () => {
    expect(CENTER_MIN).toBe(400);
    expect(SIDEBAR_MIN).toBe(240);
    expect(SIDEBAR_MAX).toBe(360);
    expect(SIDEBAR_DEFAULT).toBe(248);
    expect(SIDEBAR_COLLAPSED).toBe(56);
    expect(SIDEBAR_DRAWER_BREAKPOINT).toBe(768);
    expect(SIDEBAR_AUTO_COLLAPSE).toBe(1024);
    expect(RIGHTBAR_MIN).toBe(300);
    expect(RIGHTBAR_MAX_RATIO).toBe(0.7);
    expect(RIGHTBAR_DEFAULT_RATIO).toBe(0.42);
  });
});

describe('clampWidth', () => {
  it('clamps to the floor and ceiling and rounds', () => {
    expect(clampWidth(100, 240, 360)).toBe(240);
    expect(clampWidth(999, 240, 360)).toBe(360);
    expect(clampWidth(300.6, 240, 360)).toBe(301);
    expect(clampWidth(300.4, 240, 360)).toBe(300);
  });
});

describe('computeColumns', () => {
  it('defaults to a readable conversation and a work surface at 1440', () => {
    const c = computeColumns(
      1440,
      SIDEBAR_DEFAULT,
      Math.round(1440 * RIGHTBAR_DEFAULT_RATIO),
    );
    expect(c.sidebar).toBe(SIDEBAR_DEFAULT);
    expect(c.rightbar).toBe(605);
    expect(c.center).toBe(587);
    expect(c.center).toBeGreaterThan(CENTER_MIN);
  });

  it('keeps all three tracks when everything fits at 1440', () => {
    const c = computeColumns(1440, SIDEBAR_DEFAULT, 500);
    expect(c.sidebar).toBe(SIDEBAR_DEFAULT);
    expect(c.rightbar).toBe(500);
    expect(c.center).toBe(1440 - SIDEBAR_DEFAULT - 500);
    expect(c.center).toBeGreaterThanOrEqual(CENTER_MIN);
  });

  it('gives no right track when rightbar is 0', () => {
    const c = computeColumns(1440, SIDEBAR_DEFAULT, 0);
    expect(c.rightbar).toBe(0);
    expect(c.center).toBe(1440 - SIDEBAR_DEFAULT);
  });

  it('drops the right track when the available space is under RIGHTBAR_MIN', () => {
    // sidebar 248 + centre 400 leaves 252; a narrow frame leaves < 300 for right.
    const c = computeColumns(900, SIDEBAR_DEFAULT, 400);
    // available = 900 - 248 - 400 = 252 < 300 → no right track
    expect(c.rightbar).toBe(0);
    expect(c.center).toBe(900 - SIDEBAR_DEFAULT);
  });

  it('shrinks the right column to RIGHTBAR_MIN rather than squeezing the centre', () => {
    // available = 1024 - 248 - 400 = 376 ≥ 300, request 900 → clamp to available 376
    const c = computeColumns(1024, SIDEBAR_DEFAULT, 900);
    expect(c.rightbar).toBe(376);
    expect(c.center).toBe(CENTER_MIN);
  });

  it('caps the right column at RIGHTBAR_MAX_RATIO of the viewport', () => {
    const c = computeColumns(2000, SIDEBAR_DEFAULT, 1900);
    // 2000 * 0.7 = 1400; available = 2000 - 248 - 400 = 1352 < 1400 → 1352
    expect(c.rightbar).toBe(1352);
    const c2 = computeColumns(2000, 0, 1900, SIDEBAR_COLLAPSED);
    // sidebar collapsed 56; available = 2000 - 56 - 400 = 1544; cap 1400
    expect(c2.rightbar).toBe(1400);
  });

  it('uses collapsedWidth when the sidebar preference is 0 (closed)', () => {
    const c = computeColumns(1440, 0, 400);
    expect(c.sidebar).toBe(SIDEBAR_COLLAPSED);
    expect(c.center).toBe(1440 - SIDEBAR_COLLAPSED - 400);
  });

  it('honours a custom collapsedWidth of 0', () => {
    const c = computeColumns(1440, 0, 400, 0);
    expect(c.sidebar).toBe(0);
    expect(c.center).toBe(1440 - 400);
  });

  it('clamps the sidebar preference into the drag range', () => {
    expect(computeColumns(1440, 100, 0).sidebar).toBe(SIDEBAR_MIN);
    expect(computeColumns(1440, 9999, 0).sidebar).toBe(SIDEBAR_MAX);
  });

  it('places the sidebar edge at the midpoint when centeredSidebar is set', () => {
    const c = computeColumns(1440, SIDEBAR_DEFAULT, 0, SIDEBAR_COLLAPSED, true);
    expect(c.sidebar).toBe(720);
  });

  it('may shrink the centre to zero once the right track is gone', () => {
    // tiny frame, no right column requested: centre takes whatever is left ≥ 0
    const c = computeColumns(300, SIDEBAR_MIN, 0);
    expect(c.rightbar).toBe(0);
    expect(c.center).toBe(60);
    const tiny = computeColumns(200, SIDEBAR_MIN, 0);
    expect(tiny.center).toBe(0);
  });

  it('sums to the viewport when nothing is dropped', () => {
    const v = 1440;
    const c = computeColumns(v, SIDEBAR_DEFAULT, 500);
    expect(c.sidebar + c.center + c.rightbar).toBe(v);
  });
});
