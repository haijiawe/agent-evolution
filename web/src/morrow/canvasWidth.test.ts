// The three constants and the two clamps are the whole contract; the port keeps
// them as pure functions so the preview can be tested without a layout engine.
import { describe, expect, it } from 'vitest';
import {
  CANVAS_CHAT_MIN,
  CANVAS_DEFAULT,
  CANVAS_MAX,
  CANVAS_MIN,
  canvasLimits,
  clampCanvasWidth,
  maxCanvasWidth,
} from './canvasWidth';

describe('canvasWidth', () => {
  it('keeps the source constants unchanged', () => {
    expect(CANVAS_MIN).toBe(320);
    expect(CANVAS_MAX).toBe(960);
    expect(CANVAS_CHAT_MIN).toBe(560);
    expect(CANVAS_DEFAULT).toBe(420);
  });

  it('clamps a dragged width into range and rounds it', () => {
    expect(clampCanvasWidth(100)).toBe(CANVAS_MIN);
    expect(clampCanvasWidth(5000)).toBe(CANVAS_MAX);
    expect(clampCanvasWidth(419.6)).toBe(420);
  });

  it('uses 68vw below 1200 so the chat column survives', () => {
    expect(maxCanvasWidth(1280, 240)).toBe(480);
    expect(maxCanvasWidth(1024, 240)).toBe(Math.round(1024 * 0.68));
  });

  it('derives the wide-viewport limit from the sidebar and the chat minimum', () => {
    expect(maxCanvasWidth(2560, 240)).toBe(960);
    expect(maxCanvasWidth(1400, 240)).toBe(600);
  });

  it('never allows a max below the minimum', () => {
    expect(maxCanvasWidth(900, 240)).toBeGreaterThanOrEqual(CANVAS_MIN);
    expect(canvasLimits(800, 240)).toEqual({ min: CANVAS_MIN, max: maxCanvasWidth(800, 240) });
  });
});
