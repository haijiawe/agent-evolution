// One derivation, two callers: the shipping session header and the Morrow
// preview shell. The point of this file is that they cannot drift, so the test
// pins the precedence order rather than restating the implementation.
import { describe, expect, it } from 'vitest';
import { sessionStatus } from './sessionStatus';

describe('sessionStatus', () => {
  it('reports connecting before anything else, even when the log says ended', () => {
    expect(sessionStatus({ connecting: true, needsResync: true, status: 'ended' })).toBe('connecting');
  });

  it('reports resync before a plain ended', () => {
    expect(sessionStatus({ connecting: false, needsResync: true, status: 'ended' })).toBe('resync');
  });

  it('reports ended when the session is over', () => {
    expect(sessionStatus({ connecting: false, needsResync: false, status: 'ended' })).toBe('ended');
  });

  it('falls back to live for any other status string', () => {
    expect(sessionStatus({ connecting: false, needsResync: false, status: 'active' })).toBe('live');
    expect(sessionStatus({ connecting: false, needsResync: false, status: 'unknown-state' })).toBe('live');
  });
});
