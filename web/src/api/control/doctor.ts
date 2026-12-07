// `GET /api/control/doctor.ts`: the read-only environment report.
//
// The server returns the CLI's `--json` object verbatim, so every field is
// decoded defensively: a panel must render "not reported" instead of failing
// because a newer doctor grew a check or an older one omitted a hint.

export type DoctorStatus = 'ok' | 'warn' | 'fail' | 'skip' | 'unknown';

export interface DoctorCheck {
  name: string;
  status: DoctorStatus;
  detail: string;
  hint: string;
}

export interface DoctorReport {
  version: string;
  os: string;
  arch: string;
  rustVersion: string;
  configPath: string;
  workspace: string;
  durationMs: number;
  checks: DoctorCheck[];
}

function record(value: unknown): Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

function text(value: unknown): string {
  return typeof value === 'string' ? value : '';
}

function status(value: unknown): DoctorStatus {
  return value === 'ok' || value === 'warn' || value === 'fail' || value === 'skip'
    ? value
    : 'unknown';
}

function check(value: unknown): DoctorCheck {
  const row = record(value);
  return {
    name: text(row.name) || 'unnamed check',
    status: status(row.status),
    detail: text(row.detail),
    hint: text(row.hint),
  };
}

export function parseDoctorReport(value: unknown): DoctorReport {
  const row = record(value);
  const checks = Array.isArray(row.checks) ? row.checks.map(check) : [];
  return {
    version: text(row.version),
    os: text(row.os),
    arch: text(row.arch),
    rustVersion: text(row.rustVersion),
    configPath: text(row.configPath),
    workspace: text(row.workspace),
    durationMs: typeof row.durationMs === 'number' ? row.durationMs : 0,
    checks,
  };
}
