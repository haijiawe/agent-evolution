import { beforeEach, describe, expect, it } from 'vitest';
import {
  clearRuntimeDiagnostics,
  installRuntimeDiagnostics,
  readRuntimeDiagnostics,
} from './runtimeDiagnostics';

describe('runtime diagnostics', () => {
  beforeEach(() => {
    window.localStorage.clear();
    clearRuntimeDiagnostics();
    installRuntimeDiagnostics();
  });

  it('records an uncaught error locally without pretending it was uploaded', () => {
    window.dispatchEvent(
      new ErrorEvent('error', {
        message: 'boom',
        filename: 'app.js',
        lineno: 12,
        colno: 3,
      }),
    );
    const state = readRuntimeDiagnostics();
    expect(state.incidents).toHaveLength(1);
    expect(state.incidents[0]?.message).toBe('boom');
    expect(state.incidents[0]?.source).toBe('app.js:12:3');

    clearRuntimeDiagnostics();
    expect(readRuntimeDiagnostics().incidents).toEqual([]);
  });
});
