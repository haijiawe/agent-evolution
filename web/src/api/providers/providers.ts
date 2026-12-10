// `GET /api/providers`: the model line this process started with.
//
// This is a snapshot, not a live query. `available:false` means the server was
// embedded without a provider report, not that the route is missing; the pane
// says so instead of inventing a line. Every field is decoded defensively so a
// settings page can never fail to render because a status endpoint grew a new
// shape.

/** One stored account inside a line; empty id is the historical default. */
export interface ProviderAccount {
  id: string;
  label: string;
  active: boolean;
}

/** One built-in subscription line. */
export interface ProviderLine {
  id: string;
  label: string;
  api: string;
  endpoint: string;
  auth: string;
  active: boolean;
  accounts: ProviderAccount[];
}

/** One ordered fallback route. */
export interface ProviderRoute {
  name: string;
  provider: string;
  model: string;
  endpoint: string;
  auth: string;
  credential: string;
}

/** The whole snapshot. */
export interface ProviderReport {
  available: boolean;
  provider: string;
  account: string;
  accountSeparated: boolean;
  label: string;
  model: string;
  api: string;
  endpoint: string;
  auth: string;
  credential: string;
  contextWindowTokens: number;
  maxOutputTokens: number;
  defaults: ModelDefaults;
  fallback: ProviderRoute[];
  lines: ProviderLine[];
  note: string;
}

/** One model's saved generation defaults. `null`/empty means "not set". */
export interface ModelDefaults {
  temperature: number | null;
  topP: number | null;
  maxOutputTokens: number;
  reasoningEffort: string;
}

/** The saved row returned by `POST /api/providers/defaults`. */
export interface ProviderDefaultsReply {
  provider: string;
  model: string;
  defaults: ModelDefaults;
  restartRequired: boolean;
  message: string;
}

/** One defaults write. `null` temperature/topP and an empty effort mean unset. */
export interface ProviderDefaultsRequest {
  provider: string;
  model: string;
  temperature: number | null;
  topP: number | null;
  maxOutputTokens: number;
  reasoningEffort: string;
}

/** A successful write; it never carries a credential. */
export interface ProviderMutation {
  provider: string;
  account: string;
  label: string;
  model: string;
  restartRequired: boolean;
  message: string;
}

/** The live model switch: the next turn asks this id, no restart. */
export interface ModelSwitchReply {
  model: string;
  runtime: boolean;
  message: string;
}

/** The answer to `POST /api/providers/effort`. `effort` empty means default. */
export interface ProviderEffortReply {
  model: string;
  effort: string;
  applied: boolean;
  message: string;
}

export function parseProviderEffort(value: unknown): ProviderEffortReply {
  const body = typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : {};
  return {
    model: text(body.model),
    effort: text(body.effort),
    applied: body.applied === true,
    message: text(body.message),
  };
}

/** The model the process reads on the next turn. Moves after a live switch. */
export interface CurrentModelReply {
  model: string;
  runtime: boolean;
}

/** The handle returned when a browser login starts. */
export interface ProviderOAuthStart {
  id: string;
  provider: string;
  account: string;
  state: string;
}

/** The polled state of one browser login. `url` and `code` are instructions. */
export interface ProviderOAuthStatus {
  id: string;
  provider: string;
  account: string;
  state: string;
  url: string;
  code: string;
  message: string;
}

/** The result of one real, minimal request to a line. */
export interface ProviderProbe {
  ok: boolean;
  provider: string;
  account: string;
  model: string;
  status: number;
  latencyMs: number;
  message: string;
}

function text(value: unknown): string {
  return typeof value === 'string' ? value : '';
}

function count(value: unknown): number {
  return typeof value === 'number' && Number.isFinite(value) && value >= 0 ? value : 0;
}

function optionalNumber(value: unknown): number | null {
  return typeof value === 'number' && Number.isFinite(value) ? value : null;
}

export function parseModelDefaults(value: unknown): ModelDefaults {
  const body = typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : {};
  return {
    temperature: optionalNumber(body.temperature),
    topP: optionalNumber(body.topP),
    maxOutputTokens: count(body.maxOutputTokens),
    reasoningEffort: text(body.reasoningEffort),
  };
}

export function parseProviderDefaults(value: unknown): ProviderDefaultsReply {
  const body = typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : {};
  return {
    provider: text(body.provider),
    model: text(body.model),
    defaults: parseModelDefaults(body.defaults),
    restartRequired: body.restartRequired === true,
    message: text(body.message),
  };
}

export function parseModelSwitch(value: unknown): ModelSwitchReply {
  const body = typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : {};
  return {
    model: text(body.model),
    runtime: body.runtime === true,
    message: text(body.message),
  };
}

export function parseCurrentModel(value: unknown): CurrentModelReply {
  const body = typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : {};
  return {
    model: text(body.model),
    runtime: body.runtime === true,
  };
}

function accounts(value: unknown): ProviderAccount[] {
  if (!Array.isArray(value)) return [];
  const out: ProviderAccount[] = [];
  for (const raw of value) {
    if (typeof raw !== 'object' || raw === null) continue;
    const row = raw as Record<string, unknown>;
    const id = text(row.id);
    out.push({
      id,
      label: text(row.label) || (id === '' ? '默认' : id),
      active: row.active === true,
    });
  }
  return out;
}

function lines(value: unknown): ProviderLine[] {
  if (!Array.isArray(value)) return [];
  const out: ProviderLine[] = [];
  for (const raw of value) {
    if (typeof raw !== 'object' || raw === null) continue;
    const row = raw as Record<string, unknown>;
    const id = text(row.id);
    if (id === '') continue;
    out.push({
      id,
      label: text(row.label),
      api: text(row.api),
      endpoint: text(row.endpoint),
      auth: text(row.auth),
      active: row.active === true,
      accounts: accounts(row.accounts),
    });
  }
  return out;
}

function routes(value: unknown): ProviderRoute[] {
  if (!Array.isArray(value)) return [];
  const out: ProviderRoute[] = [];
  for (const raw of value) {
    if (typeof raw !== 'object' || raw === null) continue;
    const row = raw as Record<string, unknown>;
    const name = text(row.name);
    if (name === '') continue;
    out.push({
      name,
      provider: text(row.provider),
      model: text(row.model),
      endpoint: text(row.endpoint),
      auth: text(row.auth),
      credential: text(row.credential),
    });
  }
  return out;
}

/** Decode a response without trusting its shape. */
export function parseProviders(value: unknown): ProviderReport {
  const body = typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : {};
  return {
    available: body.available === true,
    provider: text(body.provider),
    account: text(body.account),
    accountSeparated: body.accountSeparated === true,
    label: text(body.label),
    model: text(body.model),
    api: text(body.api),
    endpoint: text(body.endpoint),
    auth: text(body.auth),
    credential: text(body.credential),
    contextWindowTokens: count(body.contextWindowTokens),
    maxOutputTokens: count(body.maxOutputTokens),
    defaults: parseModelDefaults(body.defaults),
    fallback: routes(body.fallback),
    lines: lines(body.lines),
    note: text(body.note),
  };
}

/** Decode a write acknowledgement; unknown fields are ignored. */
export function parseProviderMutation(value: unknown): ProviderMutation {
  const body = typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : {};
  return {
    provider: text(body.provider),
    account: text(body.account),
    label: text(body.label),
    model: text(body.model),
    restartRequired: body.restartRequired === true,
    message: text(body.message),
  };
}

export function parseProviderOAuthStart(value: unknown): ProviderOAuthStart {
  const body = typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : {};
  return {
    id: text(body.id),
    provider: text(body.provider),
    account: text(body.account),
    state: text(body.state),
  };
}

export function parseProviderOAuthStatus(value: unknown): ProviderOAuthStatus {
  const body = typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : {};
  return {
    id: text(body.id),
    provider: text(body.provider),
    account: text(body.account),
    state: text(body.state),
    url: text(body.url),
    code: text(body.code),
    message: text(body.message),
  };
}

export function parseProviderProbe(value: unknown): ProviderProbe {
  const body = typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : {};
  const number = typeof body.latencyMs === 'number' && body.latencyMs >= 0 ? body.latencyMs : 0;
  return {
    ok: body.ok === true,
    provider: text(body.provider),
    account: text(body.account),
    model: text(body.model),
    status: typeof body.status === 'number' ? body.status : 0,
    latencyMs: number,
    message: text(body.message),
  };
}
