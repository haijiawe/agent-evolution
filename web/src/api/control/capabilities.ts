// (no i18n import: this API module returns keys, and the rendering layer translates them)
// `GET /api/control/capabilities.ts`: what this process was configured with.
//
// The tools-in-the-last-request panel reads the session's own event log and so
// answers "what reached the model". It cannot answer "what is installed but was
// not offered" — that is configuration, and configuration is not in the log.
// This module is the other half: one GET at startup, decoded defensively,
// because a capability pane must never be the reason a page fails to render.

/** One configured capability, active or not. */
export interface CapabilityEntry {
  name: string;
  detail: string;
  /** True when this build offers it to the model right now. */
  active: boolean;
}

/** The whole snapshot, as the server sends it. */
export interface CapabilityReport {
  mode: string;
  workspace: string;
  model: string;
  plugins: CapabilityEntry[];
  experts: CapabilityEntry[];
  teams: CapabilityEntry[];
  bundles: CapabilityEntry[];
  skills: CapabilityEntry[];
  mcp: CapabilityEntry[];
}

/** One group of entries, ready to render. */
export interface ConfiguredGroup {
  group: keyof Omit<CapabilityReport, 'mode' | 'workspace' | 'model'>;
  title: string;
  detail: string;
  entries: CapabilityEntry[];
}

const GROUP_ORDER: readonly ConfiguredGroup['group'][] = [
  'plugins',
  'experts',
  'teams',
  'bundles',
  'mcp',
  'skills',
];

const GROUP_TEXT: Record<ConfiguredGroup['group'], { title: string; detail: string }> = {
  plugins: {
    title: 'cap.plugins',
    detail: 'dyn.dfed5a179f',
  },
  experts: {
    title: 'ui.87c5b89d74',
    detail: 'dyn.13afecddb8',
  },
  teams: {
    title: 'ui.21d7042ff0',
    detail: 'dyn.ed14915217',
  },
  bundles: {
    title: 'dyn.1ee334b1f1',
    detail: 'dyn.7ddb76d08a',
  },
  mcp: {
    title: 'cap.servers',
    detail: 'dyn.60296c389b',
  },
  skills: {
    title: 'cap.skills',
    detail: 'dyn.be77073fdb',
  },
};

function text(value: unknown): string {
  return typeof value === 'string' ? value : '';
}

function entries(value: unknown): CapabilityEntry[] {
  if (!Array.isArray(value)) return [];
  const out: CapabilityEntry[] = [];
  for (const raw of value) {
    if (typeof raw !== 'object' || raw === null) continue;
    const row = raw as { name?: unknown; detail?: unknown; active?: unknown };
    const name = text(row.name);
    if (name === '') continue;
    out.push({
      name,
      detail: text(row.detail),
      // Only an explicit true counts. A missing flag reads as "not offered",
      // which is the safe direction for a pane about what the model can reach.
      active: row.active === true,
    });
  }
  return out;
}

/** Decode a response without trusting its shape. */
export function parseReport(value: unknown): CapabilityReport {
  const body = typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : {};
  return {
    mode: text(body.mode),
    workspace: text(body.workspace),
    model: text(body.model),
    plugins: entries(body.plugins),
    experts: entries(body.experts),
    teams: entries(body.teams),
    bundles: entries(body.bundles),
    skills: entries(body.skills),
    mcp: entries(body.mcp),
  };
}

/** Non-empty groups in a fixed order, so the pane does not reshuffle on reload. */
export function configuredGroups(report: CapabilityReport): ConfiguredGroup[] {
  const groups: ConfiguredGroup[] = [];
  for (const group of GROUP_ORDER) {
    const found = report[group];
    if (found.length === 0) continue;
    groups.push({ group, ...GROUP_TEXT[group], entries: found });
  }
  return groups;
}

/** How many rows in the report are configured but not offered right now. */
export function inactiveCount(report: CapabilityReport): number {
  let count = 0;
  for (const group of GROUP_ORDER) {
    for (const entry of report[group]) {
      if (!entry.active) count += 1;
    }
  }
  return count;
}