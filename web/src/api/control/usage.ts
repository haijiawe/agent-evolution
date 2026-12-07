// `GET /api/sessions/{id}/usage`: token totals the log can prove.
//
// No price table exists in this build, so this module has no money field and
// never derives one. A provider that reported no usage leaves `reportedMessages`
// at zero; the panel must say "not reported" rather than show a convincing 0.

export interface SessionUsage {
  session: string;
  model: string;
  turns: number;
  reportedMessages: number;
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
  contextTokens: number;
  compactions: number;
}

function num(value: unknown): number {
  return typeof value === 'number' && Number.isFinite(value) && value >= 0 ? value : 0;
}

function text(value: unknown): string {
  return typeof value === 'string' ? value : '';
}

export function parseUsage(value: unknown): SessionUsage | null {
  if (typeof value !== 'object' || value === null) return null;
  const row = value as Record<string, unknown>;
  const session = text(row.session);
  if (session === '') return null;
  return {
    session,
    model: text(row.model),
    turns: num(row.turns),
    reportedMessages: num(row.reportedMessages),
    inputTokens: num(row.inputTokens),
    outputTokens: num(row.outputTokens),
    cacheReadTokens: num(row.cacheReadTokens),
    cacheWriteTokens: num(row.cacheWriteTokens),
    contextTokens: num(row.contextTokens),
    compactions: num(row.compactions),
  };
}
