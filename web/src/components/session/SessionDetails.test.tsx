import { afterEach, describe, expect, it } from 'vitest';
import { useState } from 'react';
import { interact, mount, type Mounted } from '../../test/render';
import { SessionDetails, type SessionDetailSection } from './SessionDetails';

let live: Mounted | null = null;

afterEach(() => {
  live?.unmount();
  live = null;
});

function Harness() {
  const [section, setSection] = useState<SessionDetailSection>('tools');
  return (
    <SessionDetails
      section={section}
      onSection={setSection}
      sections={{
        tools: <div data-testid="tools-face">工具</div>,
        subagents: <div data-testid="subagents-face">子代理</div>,
        delivery: <div data-testid="delivery-face">交付</div>,
        usage: <div data-testid="usage-face">成本</div>,
        teams: <div data-testid="teams-face">团队</div>,
      }}
    />
  );
}

describe('SessionDetails', () => {
  it('opens with one face mounted and mounts the others only when visited', () => {
    live = mount(<Harness />);
    const container = live.container;
    expect(container.querySelector('[data-testid="tools-face"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="usage-face"]')).toBeNull();
    // A tab may only point at a panel that has been mounted.
    expect(
      container.querySelector('[data-testid="session-details-tab-tools"]')?.getAttribute('aria-controls'),
    ).toBe('session-details-panel-tools');
    expect(
      container.querySelector('[data-testid="session-details-tab-usage"]')?.getAttribute('aria-controls'),
    ).toBeNull();

    interact(() => {
      (container.querySelector('[data-testid="session-details-tab-usage"]') as HTMLElement).click();
    });
    expect(container.querySelector('[data-testid="usage-face"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="session-details-panel-tools"]')).not.toBeNull();
    expect((container.querySelector('[data-testid="session-details-panel-tools"]') as HTMLElement).hidden).toBe(
      true,
    );

    // Back to tools: the visited usage face stays mounted, just hidden.
    interact(() => {
      (container.querySelector('[data-testid="session-details-tab-tools"]') as HTMLElement).click();
    });
    expect((container.querySelector('[data-testid="session-details-panel-usage"]') as HTMLElement).hidden).toBe(
      true,
    );
  });

  it('moves between faces with arrow keys and keeps focus on the tab', () => {
    live = mount(<Harness />);
    const container = live.container;
    const tablist = container.querySelector('[role="tablist"]') as HTMLElement;

    interact(() => {
      tablist.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
    });
    expect(container.querySelector('[data-testid="session-details-tab-subagents"]')?.getAttribute('aria-selected')).toBe(
      'true',
    );
    expect(document.activeElement).toBe(container.querySelector('[data-testid="session-details-tab-subagents"]'));

    interact(() => {
      tablist.dispatchEvent(new KeyboardEvent('keydown', { key: 'End', bubbles: true }));
    });
    expect(container.querySelector('[data-testid="session-details-tab-teams"]')?.getAttribute('aria-selected')).toBe(
      'true',
    );

    interact(() => {
      tablist.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
    });
    expect(container.querySelector('[data-testid="session-details-tab-tools"]')?.getAttribute('aria-selected')).toBe(
      'true',
    );
  });
});
