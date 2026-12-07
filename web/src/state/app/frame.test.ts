import { beforeEach, describe, expect, it } from 'vitest';
import { readRightWidth, writeRightWidth, RIGHT_WIDTH_KEY } from './frame';

beforeEach(() => {
  window.localStorage.clear();
});

describe('frame width persistence', () => {
  it('round-trips a width through localStorage', () => {
    writeRightWidth(700);
    expect(window.localStorage.getItem(RIGHT_WIDTH_KEY)).toBe('700');
    expect(readRightWidth(800)).toBe(700);
  });

  it('falls back when the stored value is missing or not a number', () => {
    expect(readRightWidth(640)).toBe(640);
    window.localStorage.setItem(RIGHT_WIDTH_KEY, 'not-a-width');
    expect(readRightWidth(640)).toBe(640);
  });

  it('clamps a saved width below the right column floor', () => {
    window.localStorage.setItem(RIGHT_WIDTH_KEY, '120');
    expect(readRightWidth(640)).toBe(300);
  });
});
