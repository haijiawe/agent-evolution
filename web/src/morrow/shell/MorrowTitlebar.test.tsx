
// 目标徽记：日志里有 goal 就画，没有就不画——空壳比没有更糟。
import { describe, expect, it } from 'vitest';
import { MorrowTitlebar } from './MorrowTitlebar';
import { demoModel } from '../shared/demo';
import { mount } from '../../test/render';

describe('MorrowTitlebar goal', () => {
  it('draws the goal with its round out of the budget', () => {
    const model = demoModel('demo-morrow');
    const view = mount(<MorrowTitlebar model={model} onLeave={() => undefined} />);
    const pill = view.container.querySelector('.tb-goal');
    expect(pill).not.toBeNull();
    expect(pill?.textContent).toContain('第 2/5 轮');
    expect(pill?.getAttribute('aria-label')).toBe(model.goal?.text);
    view.unmount();
  });

  it('draws nothing when the session pursues no goal', () => {
    const model = { ...demoModel('demo-morrow'), goal: null };
    const view = mount(<MorrowTitlebar model={model} onLeave={() => undefined} />);
    expect(view.container.querySelector('.tb-goal')).toBeNull();
    view.unmount();
  });

  it('carries the status as a class so colour is not the only signal', () => {
    const model = { ...demoModel('demo-morrow'), goal: { text: 'x', status: 'blocked', round: 1, maxRounds: 2 } };
    const view = mount(<MorrowTitlebar model={model} onLeave={() => undefined} />);
    expect(view.container.querySelector('.tb-goal.is-blocked')).not.toBeNull();
    view.unmount();
  });
});
