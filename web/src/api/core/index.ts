// `GET /api/core/index.ts` and `POST /api/index/rebuild`: the derived search index.
//
// `available:false` is a normal answer on a fresh install, so it is a field and
// not an HTTP error. Every other field is decoded defensively: a panel that
// cannot read one number must still offer the rebuild button.

export interface IndexStats {
  sessions: number;
  events: number;
  bytes: number;
}

export interface IndexReport {
  available: boolean;
  db: string;
  mode: string;
  stats: IndexStats | null;
  message: string;
}

function record(value: unknown): Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

function text(value: unknown): string {
  return typeof value === 'string' ? value : '';
}

function count(value: unknown): number {
  return typeof value === 'number' && Number.isFinite(value) && value >= 0 ? value : 0;
}

export function parseIndexReport(value: unknown): IndexReport {
  const row = record(value);
  const stats = record(row.stats);
  const hasStats =
    typeof row.stats === 'object' && row.stats !== null && !Array.isArray(row.stats);
  return {
    available: row.available === true,
    db: text(row.db),
    mode: text(row.mode),
    stats: hasStats
      ? {
          sessions: count(stats.sessions),
          events: count(stats.events),
          bytes: count(stats.bytes),
        }
      : null,
    message: text(row.message),
  };
}
