// 宿主详情页的只读数据面：五个分面都在，工具分面用 model 的 toolNames，
// 其余三个 GET 失败不把已经读到的工具清单擦掉。
import { describe, expect, it } from 'vitest';
import { MorrowHostDetails } from './MorrowHostDetails';
import type { HostDetailsSource } from './MorrowHostDetails';
import { mount, waitFor } from '../../test/render';

function source(overrides: Partial<HostDetailsSource> = {}): HostDetailsSource {
  return {
    capabilities: () => Promise.resolve({
      mode: 'general',
      workspace: 'demo',
      model: 'deepseek',
      plugins: [],
      experts: [],
      teams: [],
      bundles: [],
      skills: [],
      mcp: [],
    }),
    subagents: (id) => Promise.resolve({ session: id, count: 0, subagents: [] }),
    delivery: (id) => Promise.resolve({ session: id }),
    usage: () => Promise.resolve({} as never),
    teams: () => Promise.resolve({ boards: [] } as never),
    ...overrides,
  };
}

describe('MorrowHostDetails', () => {
  it('renders the five old detail tabs and the session tool names', async () => {
    const view = mount(
      <MorrowHostDetails
        sessionId="s_1"
        toolNames={['fs_read', 'fs_edit']}
        source={source()}
      />,
    );
    await waitFor(() => view.container.textContent?.includes('工具') === true);
    const tabs = Array.from(view.container.querySelectorAll('.session-details-tab')).map((node) => node.textContent);
    expect(tabs).toEqual(['工具', '子代理', '交付', '成本', '团队']);
    await waitFor(() => view.container.textContent?.includes('fs_read') === true);
    expect(view.container.textContent).toContain('上次请求共 2 个');
    view.unmount();
  });

  it('keeps the tools pane when the configured snapshot fails', async () => {
    const view = mount(
      <MorrowHostDetails
        sessionId="s_1"
        toolNames={['fs_read']}
        source={source({ capabilities: () => Promise.reject(new Error('snapshot offline')) })}
      />,
    );
    await waitFor(() => view.container.textContent?.includes('snapshot offline') === true);
    expect(view.container.textContent).toContain('fs_read');
    view.unmount();
  });
});
