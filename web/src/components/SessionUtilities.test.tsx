// The production adapter's one non-trivial job: `GET /api/schedules` returns a
// registry report, while the panel takes flat rows plus registry diagnostics.
// This test pins that split and the scrim's close callback.
import { describe, expect, it, vi } from 'vitest';
import { readFileSync } from 'node:fs';
import type { HearthApi } from '../api/client';
import type { ScheduleReport } from '../api/schedules';
import { SessionUtilities } from './SessionUtilities';
import { interact, mount, waitFor } from '../test/render';

// The production CSS is not injected into jsdom (Vitest stubs CSS imports),
// so the breakpoint guard reads the source the same way `firstScreen.test.ts`
// reads TSX. The path is relative to `web/`, which is where `npm test` runs.
const utilitiesCss = readFileSync('src/styles/session-utilities.css', 'utf8');

function report(): ScheduleReport {
  return {
    tasks: [
      {
        id: 'a1c',
        rule: 'FREQ=DAILY',
        prompt: '整理收件箱',
        nextMs: null,
        lastRunMs: null,
        runs: 2,
        createdMs: 1,
        startMs: 1,
      },
    ],
    path: '/data/schedules.json',
    diagnostics: ['line 3 has no prompt'],
  };
}

function fakeApi(): HearthApi {
  return {
    schedules: async () => report(),
  } as unknown as HearthApi;
}

describe('SessionUtilities', () => {
  it('keeps the panel track visible below the Morrow canvas breakpoint', () => {
    // The preview shell hides its 360px right canvas under 1280px. The
    // production drawer is the whole overlay, so inheriting that rule would
    // leave only a black panel. The stronger `.morrow-root.hs-utility` rule is
    // the fix; this guard makes the dependency visible before a browser run.
    expect(utilitiesCss).toMatch(
      /\.morrow-root\.hs-utility \.mo-canvas-track\s*\{[^}]*display:\s*flex;/s,
    );
  });

  it('maps a schedule report to rows and shows registry diagnostics once', async () => {
    const onClose = vi.fn();
    const view = mount(
      <SessionUtilities
        api={fakeApi()}
        sessionId="s-1"
        workspace="/work"
        panel="schedules"
        onClose={onClose}
      />,
    );

    await waitFor(() => view.container.querySelectorAll('.mo-sched').length === 1);
    expect(view.container.textContent ?? '').toContain('FREQ=DAILY');
    expect(view.container.textContent ?? '').toContain('line 3 has no prompt');
    expect(view.container.querySelectorAll('.mo-sched-registry-note').length).toBe(1);

    interact(() => {
      const scrim = view.container.querySelector<HTMLButtonElement>('.hs-utility-scrim');
      if (scrim === null) throw new Error('missing scrim');
      scrim.click();
    });
    expect(onClose).toHaveBeenCalledTimes(1);
    view.unmount();
  });
});
