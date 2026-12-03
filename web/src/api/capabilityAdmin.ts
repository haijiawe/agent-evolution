// The write half of the capabilities section: skills on disk and MCP entries in
// config.json. Both are owned by the CLI; this module only types what the server
// answers, and refuses to invent an entry the server did not send.

export interface SkillEntry {
  name: string;
  description: string;
  root: string;
  dir: string;
  path: string;
  enabled: boolean;
}

export interface SkillsReport {
  roots: string[];
  skills: SkillEntry[];
}

export interface McpEntry {
  name: string;
  transport: string;
  command: string[];
  url: string;
  enabled: boolean;
  complete: boolean;
  problem: string;
}

export interface McpReport {
  servers: McpEntry[];
}

export interface MutationReply {
  name: string;
  enabled: boolean;
  message: string;
}

export interface SkillInstallRequest {
  from: string;
  rename?: string;
  force?: boolean;
}

export interface McpInstallRequest {
  name: string;
  transport?: string;
  command?: string[];
  url?: string;
  env?: string[];
  headers?: Record<string, string>;
}

function text(value: unknown): string {
  return typeof value === 'string' ? value : '';
}

function strings(value: unknown): string[] {
  return Array.isArray(value)
    ? value.filter((item): item is string => typeof item === 'string')
    : [];
}

export function parseSkills(value: unknown): SkillsReport {
  const body = typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : {};
  const skills: SkillEntry[] = [];
  for (const raw of Array.isArray(body.skills) ? body.skills : []) {
    if (typeof raw !== 'object' || raw === null) continue;
    const row = raw as Record<string, unknown>;
    const name = text(row.name);
    if (name === '') continue;
    skills.push({
      name,
      description: text(row.description),
      root: text(row.root),
      dir: text(row.dir),
      path: text(row.path),
      enabled: row.enabled !== false,
    });
  }
  return { roots: strings(body.roots), skills };
}

export function parseMcp(value: unknown): McpReport {
  const body = typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : {};
  const servers: McpEntry[] = [];
  for (const raw of Array.isArray(body.servers) ? body.servers : []) {
    if (typeof raw !== 'object' || raw === null) continue;
    const row = raw as Record<string, unknown>;
    const name = text(row.name);
    if (name === '') continue;
    servers.push({
      name,
      transport: text(row.transport),
      command: strings(row.command),
      url: text(row.url),
      enabled: row.enabled !== false,
      complete: row.complete === true,
      problem: text(row.problem),
    });
  }
  return { servers };
}

export function parseMutation(value: unknown): MutationReply | null {
  if (typeof value !== 'object' || value === null) return null;
  const body = value as Record<string, unknown>;
  const name = text(body.name);
  if (name === '') return null;
  return { name, enabled: body.enabled === true, message: text(body.message) };
}
