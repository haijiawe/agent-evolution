// `GET /api/providers/catalog`: a live upstream `GET /models` answer.
//
// This is the only model list the settings panel renders: the server asks the
// configured line and returns what it actually declared, never local history.

/** One live catalogue row. Missing numbers are zero; empty lists are unknown. */
export interface ProviderCatalogModel {
  id: string;
  name: string;
  contextWindowTokens: number;
  maxOutputTokens: number;
  reasoning: boolean;
  reasoningEfforts: string[];
  capabilities: string[];
  configured: boolean;
}

/** `GET /api/providers/catalog`: a live upstream `GET /models` answer. */
export interface ProviderCatalog {
  ok: boolean;
  provider: string;
  account: string;
  status: number;
  latencyMs: number;
  models: ProviderCatalogModel[];
  truncated: boolean;
  message: string;
}

function strings(value: unknown): string[] {
  if (!Array.isArray(value)) return [];
  return value.filter((row): row is string => typeof row === 'string' && row.trim() !== '');
}

export function parseCatalog(value: unknown): ProviderCatalog {
  const body = typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : {};
  const rows: ProviderCatalogModel[] = [];
  if (Array.isArray(body.models)) {
    for (const raw of body.models) {
      if (typeof raw !== 'object' || raw === null) continue;
      const row = raw as Record<string, unknown>;
      const id = text(row.id);
      if (id === '') continue;
      rows.push({
        id,
        name: text(row.name),
        contextWindowTokens: num(row.contextWindowTokens),
        maxOutputTokens: num(row.maxOutputTokens),
        reasoning: row.reasoning === true,
        reasoningEfforts: strings(row.reasoningEfforts),
        capabilities: strings(row.capabilities),
        configured: row.configured === true,
      });
    }
  }
  return {
    ok: body.ok === true,
    provider: text(body.provider),
    account: text(body.account),
    status: typeof body.status === 'number' ? body.status : 0,
    latencyMs: num(body.latencyMs),
    models: rows,
    truncated: body.truncated === true,
    message: text(body.message),
  };
}

function num(value: unknown): number {
  return typeof value === 'number' && Number.isFinite(value) && value >= 0 ? value : 0;
}

function text(value: unknown): string {
  return typeof value === 'string' ? value : '';
}
