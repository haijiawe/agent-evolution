// Which turn, if any, offers the "retry last turn" action.
//
// A retry is only meaningful when the newest turn has an ending that says it
// failed. An open turn has no ending yet, and a completed turn must not be
// repeated: doing so would run its side effects a second time. Keeping this
// rule here, in one pure function, is what lets the button and the server agree
// about what "last turn" means.
import type { Row } from '../transcript/rows';

export interface FailedTurn {
  turn: number;
  reason: 'error' | 'cancelled' | 'interrupted';
}

export function lastFailedTurn(rows: readonly Row[]): FailedTurn | null {
  let newest = 0;
  for (const row of rows) {
    if (row.kind === 'turn' && row.turn > newest) newest = row.turn;
  }
  if (newest === 0) return null;

  for (let index = rows.length - 1; index >= 0; index -= 1) {
    const row = rows[index];
    if (row === undefined || row.kind !== 'turn' || row.turn !== newest) continue;
    if (row.phase !== 'end') continue;
    if (
      row.reason === 'error' ||
      row.reason === 'cancelled' ||
      row.reason === 'interrupted'
    ) {
      return { turn: newest, reason: row.reason };
    }
    return null;
  }
  return null;
}
