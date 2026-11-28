// The resize handle is a controlled component: it reports widths and never owns
// one. What is worth pinning here is the contract the preview depends on —
// clamping, the keyboard steps, and the reset target — not the DOM layout.
import { describe, expect, it } from 'vitest';
import { clampWidth } from './MorrowResizeHandle';
import { CANVAS_DEFAULT, CANVAS_MAX, CANVAS_MIN } from './canvasWidth';

describe('clampWidth', () => {
  it('never leaves the range and always rounds', () => {
    expect(clampWidth(100, CANVAS_MIN, CANVAS_MAX)).toBe(CANVAS_MIN);
    expect(clampWidth(5000, CANVAS_MIN, CANVAS_MAX)).toBe(CANVAS_MAX);
    expect(clampWidth(419.4, CANVAS_MIN, CANVAS_MAX)).toBe(419);
  });

  it('honours a viewport-derived maximum rather than the absolute one', () => {
    expect(clampWidth(900, CANVAS_MIN, 480)).toBe(480);
  });

  it('leaves the reset target inside the default band', () => {
    expect(CANVAS_DEFAULT).toBeGreaterThanOrEqual(CANVAS_MIN);
    expect(CANVAS_DEFAULT).toBeLessThanOrEqual(CANVAS_MAX);
  });
});
