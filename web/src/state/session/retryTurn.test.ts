import { describe, expect, it } from 'vitest';
import type { Row, TurnRow } from '../transcript/rows';
import { lastFailedTurn } from './retryTurn';

function turn(turnNumber: number, phase: 'start' | 'end', reason?: string): TurnRow {
  return {
    kind: 'turn',
    key: `turn-${String(turnNumber)}-${phase}`,
    seq: turnNumber * 2 + (phase === 'end' ? 1 : 0),
    ts: 0,
    turn: turnNumber,
    phase,
    ...(reason === undefined ? {} : { reason }),
  };
}

function rows(...items: Row[]): Row[] {
  return items;
}

describe('lastFailedTurn', () => {
  it('offers a retry when the newest turn ended in error', () => {
    expect(lastFailedTurn(rows(turn(1, 'start'), turn(1, 'end', 'error')))).toEqual({
      turn: 1,
      reason: 'error',
    });
  });

  it('offers a retry when the newest turn was cancelled', () => {
    expect(lastFailedTurn(rows(turn(1, 'start'), turn(1, 'end', 'cancelled')))).toEqual({
      turn: 1,
      reason: 'cancelled',
    });
  });

  it('offers a retry when the newest turn was interrupted by a dead host', () => {
    expect(lastFailedTurn(rows(turn(1, 'start'), turn(1, 'end', 'interrupted')))).toEqual({
      turn: 1,
      reason: 'interrupted',
    });
  });

  it('does not offer a retry for a completed turn', () => {
    expect(lastFailedTurn(rows(turn(1, 'start'), turn(1, 'end', 'completed')))).toBeNull();
  });

  it('does not offer a retry while the newest turn is still open', () => {
    expect(
      lastFailedTurn(rows(turn(1, 'start'), turn(1, 'end', 'error'), turn(2, 'start'))),
    ).toBeNull();
  });

  it('ignores the ending of an older turn once a newer turn exists', () => {
    expect(
      lastFailedTurn(rows(turn(1, 'start'), turn(1, 'end', 'error'), turn(2, 'end', 'completed'))),
    ).toBeNull();
  });

  it('returns nothing before any turn exists', () => {
    expect(lastFailedTurn([])).toBeNull();
  });
});
