import { describe, expect, it } from 'vitest';
import { parseDoctorReport } from './doctor';

describe('parseDoctorReport', () => {
  it('keeps every check and its verdict', () => {
    const report = parseDoctorReport({
      version: '0.4.0',
      os: 'windows',
      arch: 'x86_64',
      rustVersion: 'rustc 1.85.0',
      configPath: 'C:/cfg.json',
      workspace: 'C:/work',
      durationMs: 55,
      checks: [
        { name: 'model', status: 'ok', detail: 'HTTP 200' },
        { name: 'mcp', status: 'skip', detail: 'not configured', hint: 'install one' },
      ],
    });
    expect(report.checks).toHaveLength(2);
    expect(report.checks[0]).toMatchObject({ name: 'model', status: 'ok', hint: '' });
    expect(report.checks[1]).toMatchObject({ name: 'mcp', status: 'skip', hint: 'install one' });
    expect(report.durationMs).toBe(55);
  });

  it('degrades a missing or unknown shape without throwing', () => {
    const report = parseDoctorReport({ checks: [{ name: 'x', status: 'surprise' }, null] });
    expect(report.version).toBe('');
    expect(report.durationMs).toBe(0);
    expect(report.checks[0]?.status).toBe('unknown');
    expect(report.checks[1]?.name).toBe('unnamed check');
  });
});
