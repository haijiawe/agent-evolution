// GET /healthz is the one endpoint that says what process the reader is looking
// at. It is unauthenticated and the version is a build version, not the wire
// protocol; callers must not use it to gate features.
import { HeaderVersion } from '../core/protocol';
import type { Health } from '../core/types';
import { t as tx } from '../../i18n';


function trimTrailingSlash(baseUrl: string): string {
  return baseUrl.endsWith('/') ? baseUrl.slice(0, -1) : baseUrl;
}

/**
 * Narrow an unknown /healthz body into Health. A missing or blank version is
 * null, never an invented value; that is what lets the sidebar keep its “—” and
 * the settings page say it could not read the version.
 *
 * @param body - decoded JSON from the endpoint.
 * @returns the usable health record, or null when the body is not one.
 */
export function readHealth(body: unknown): Health | null {
  if (typeof body !== 'object' || body === null) return null;
  const record = body as Record<string, unknown>;
  const version = record['version'];
  if (typeof version !== 'string' || version.trim() === '') return null;
  return {
    status: typeof record['status'] === 'string' ? record['status'] : '',
    protocol: typeof record['protocol'] === 'number' ? record['protocol'] : 0,
    version,
    uptimeMs: typeof record['uptimeMs'] === 'number' ? record['uptimeMs'] : 0,
  };
}

/**
 * Fetch the running process's health. No token is added: the route is open by
 * contract, and the sidebar only needs the version.
 *
 * @param baseUrl - origin of the server; '' means the page's own origin.
 * @returns the health record once both the HTTP response and body are usable.
 */
export async function fetchHealth(baseUrl = ''): Promise<Health> {
  const response = await fetch(`${trimTrailingSlash(baseUrl)}/healthz`, {
    headers: { Accept: 'application/json', [HeaderVersion]: '1' },
  });
  if (!response.ok) throw new Error(tx("dyn.74e3fb55f7", { v1: String(response.status) }));
  const health = readHealth((await response.json()) as unknown);
  if (health === null) throw new Error(tx("dyn.fa37a059d8"));
  return health;
}
