import { describe, expect, it } from 'vitest';
import { HostTeamPanel } from './HostTeamPanel';
import { mount } from '../../test/render';

describe('HostTeamPanel', () => {
  it('asks for a session instead of fetching team data without one', () => {
    const view = mount(<HostTeamPanel sessionId={null} toolNames={[]} />);
    expect(view.container.querySelector('[data-testid="host-team-empty"]')).not.toBeNull();
    expect(view.container.textContent).toContain('还没有可查看的团队');
    view.unmount();
  });
});
