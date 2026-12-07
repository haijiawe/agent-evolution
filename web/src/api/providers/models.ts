// `GET /api/providers/models`: models observed in this workspace's logs.
//
// This is not an upstream catalogue. The server explicitly does not invent one;
// the panel labels it so an empty list does not read as "the line has no models".

export interface ModelUse {
  model: string;
  sessions: number;
}

export interface ProviderModelsReport {
  configured: string;
  models: ModelUse[];
  scanned: number;
  unreadable: number;
  truncated: boolean;
  note: string;
}

function num(value: unknown): number {
  return typeof value === 'number' && Number.isFinite(value) && value >= 0 ? value : 0;
}

function text(value: unknown): string {
  return typeof value === 'string' ? value : '';
}

export function parseModels(value: unknown): ProviderModelsReport {
  const body = typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : {};
  const rows: ModelUse[] = [];
  if (Array.isArray(body.models)) {
    for (const raw of body.models) {
      if (typeof raw !== 'object' || raw === null) continue;
      const row = raw as Record<string, unknown>;
      const model = text(row.model);
      if (model === '') continue;
      rows.push({ model, sessions: num(row.sessions) });
    }
  }
  return {
    configured: text(body.configured),
    models: rows,
    scanned: num(body.scanned),
    unreadable: num(body.unreadable),
    truncated: body.truncated === true,
    note: text(body.note),
  };
}
