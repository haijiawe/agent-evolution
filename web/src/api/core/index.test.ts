import { describe, expect, it } from 'vitest';
import { parseIndexReport } from './index';

describe('parseIndexReport', () => {
  it('reads totals and ignores the session list the CLI also prints', () => {
    const report = parseIndexReport({
      available: true,
      db: 'C:\\data\\index.db',
      mode: 'rebuilt',
      stats: { sessions: 7, events: 91, bytes: 4096 },
      sessions: [{ id: 's1' }],
    });
    expect(report.available).toBe(true);
    expect(report.db).toBe('C:\\data\\index.db');
    expect(report.mode).toBe('rebuilt');
    expect(report.stats).toEqual({ sessions: 7, events: 91, bytes: 4096 });
  });

  it('keeps a missing index distinct from zero rows', () => {
    const report = parseIndexReport({ available: false, db: 'C:\\data\\index.db' });
    expect(report.available).toBe(false);
    expect(report.stats).toBeNull();
  });

  it('does not turn malformed counts into numbers the panel would print', () => {
    const report = parseIndexReport({
      available: true,
      db: 'x',
      stats: { sessions: '7', events: null, bytes: -1 },
    });
    expect(report.stats).toEqual({ sessions: 0, events: 0, bytes: 0 });
  });
});
