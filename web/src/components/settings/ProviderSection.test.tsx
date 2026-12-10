import { afterEach, describe, expect, it, vi } from 'vitest';
import { ProviderSection, type ProviderWriter } from './ProviderSection';
import type { ProviderDefaultsRequest, ProviderReport } from '../../api/providers/providers';
import { flush, interact, mount, typeInto, type Mounted } from '../../test/render';

let live: Mounted | null = null;

afterEach(() => {
  live?.unmount();
  live = null;
});

function report(overrides: Partial<ProviderReport> = {}): ProviderReport {
  return {
    available: true,
    provider: 'anthropic',
    account: '',
    accountSeparated: true,
    label: 'Claude subscription',
    model: 'claude-sonnet-4',
    api: 'anthropic',
    endpoint: 'api.anthropic.com',
    auth: 'oauth',
    credential: 'token-file',
    contextWindowTokens: 200000,
    maxOutputTokens: 8192,
    defaults: {
      temperature: null,
      topP: null,
      maxOutputTokens: 0,
      reasoningEffort: '',
    },
    fallback: [],
    lines: [
      {
        id: 'anthropic',
        label: 'Claude subscription',
        api: 'anthropic',
        endpoint: 'api.anthropic.com',
        auth: 'oauth',
        active: true,
        accounts: [
          { id: '', label: '默认', active: true },
          { id: 'work', label: 'work', active: false },
        ],
      },
      {
        id: 'glm-coding-plan-key',
        label: 'GLM Coding Plan (key)',
        api: 'openai',
        endpoint: 'open.bigmodel.cn',
        auth: 'api-key',
        active: false,
        accounts: [],
      },
    ],
    note: 'snapshot',
    ...overrides,
  };
}

function writer(overrides: Partial<ProviderWriter> = {}): ProviderWriter {
  return {
    selectProvider: vi.fn(async (provider: string, model: string, account: string) => ({
      provider,
      account,
      label: 'line',
      model,
      restartRequired: true,
      message: 'written; restart',
    })),
    selectModel: vi.fn(async (model: string) => ({
      model,
      runtime: true,
      message: 'switched',
    })),
    setProviderKey: vi.fn(
      async (provider: string, _key: string, model: string, account: string) => ({
        provider,
        account,
        label: 'line',
        model,
        restartRequired: true,
        message: 'key written; restart',
      }),
    ),
    startProviderOAuth: vi.fn(async (provider: string, account: string) => ({
      id: 'login-1',
      provider,
      account,
      state: 'starting',
    })),
    providerOAuthStatus: vi.fn(async () => ({
      id: 'login-1',
      provider: 'anthropic',
      account: '',
      state: 'waiting',
      url: 'https://example.test/authorize',
      code: 'ABCD',
      message: 'waiting',
    })),
    probeProvider: vi.fn(async (provider: string, model: string, account: string) => ({
      ok: true,
      provider,
      account,
      model,
      status: 200,
      latencyMs: 12,
      message: '线路已响应',
    })),
    saveProviderDefaults: vi.fn(async (request: ProviderDefaultsRequest) => ({
      provider: 'openai',
      model: request.model,
      defaults: {
        temperature: request.temperature,
        topP: request.topP,
        maxOutputTokens: request.maxOutputTokens,
        reasoningEffort: request.reasoningEffort,
      },
      restartRequired: true,
      message: 'saved; restart',
    })),
    ...overrides,
  };
}

function text(container: HTMLElement): string {
  return container.textContent ?? '';
}

describe('ProviderSection', () => {
  it('names the running line, its credential source and its fallbacks', () => {
    live = mount(
      <ProviderSection
        report={report({
          fallback: [
            {
              name: 'backup',
              provider: 'openai',
              model: '',
              endpoint: 'api.openai.com',
              auth: 'api-key',
              credential: 'environment',
            },
          ],
        })}
        loading={false}
        error={null}
        onRetry={() => undefined}
      />,
    );
    const body = text(live.container);
    expect(body).toContain('Claude subscription');
    expect(body).toContain('claude-sonnet-4');
    expect(body).toContain('api.anthropic.com');
    expect(body).toContain('令牌文件');
    expect(body).toContain('200,000');
    expect(body).toContain('backup');
    expect(body).toContain('继承主线路');
    expect(body).toContain('没有提供写入口');
    expect(body).not.toContain('secret');
  });

  it('renders the built-in catalogue and switches an inactive line', async () => {
    const api = writer();
    live = mount(
      <ProviderSection
        report={report()}
        loading={false}
        error={null}
        writer={api}
        onRetry={() => undefined}
      />,
    );
    const body = text(live.container);
    expect(body).toContain('内置线路');
    expect(body).toContain('当前');
    const button = live.container.querySelector<HTMLButtonElement>(
      '[data-testid="settings-provider-switch-glm-coding-plan-key"]',
    );
    expect(button).not.toBeNull();
    interact(() => {
      button?.click();
    });
    await flush();
    expect(api.selectProvider).toHaveBeenCalledWith(
      'glm-coding-plan-key',
      'claude-sonnet-4',
      '',
    );
    expect(text(live.container)).toContain('written; restart');
  });

  it('writes an API key once, clears the field, and never renders the key', async () => {
    const api = writer();
    live = mount(
      <ProviderSection
        report={report()}
        loading={false}
        error={null}
        writer={api}
        onRetry={() => undefined}
      />,
    );
    const input = live.container.querySelector<HTMLInputElement>(
      '[data-testid="settings-provider-key"]',
    );
    expect(input).not.toBeNull();
    if (input === null) return;
    typeInto(input, 'sk-test-secret');
    const submit = live.container.querySelector<HTMLButtonElement>(
      '[data-testid="settings-provider-key-submit"]',
    );
    expect(submit).not.toBeNull();
    interact(() => {
      submit?.click();
    });
    await flush();
    expect(api.setProviderKey).toHaveBeenCalledWith(
      'glm-coding-plan-key',
      'sk-test-secret',
      'claude-sonnet-4',
      '',
    );
    expect(input.value).toBe('');
    expect(text(live.container)).not.toContain('sk-test-secret');
    expect(text(live.container)).toContain('key written; restart');
  });

  it('starts a browser login and renders the URL and user code, never a token', async () => {
    const api = writer();
    live = mount(
      <ProviderSection
        report={report()}
        loading={false}
        error={null}
        writer={api}
        onRetry={() => undefined}
      />,
    );
    const login = live.container.querySelector<HTMLButtonElement>(
      '[data-testid="settings-provider-oauth-anthropic"]',
    );
    expect(login).not.toBeNull();
    interact(() => {
      login?.click();
    });
    await flush();
    expect(api.startProviderOAuth).toHaveBeenCalledWith('anthropic', '');
    expect(text(live.container)).toContain('等待浏览器授权');
    expect(text(live.container)).toContain('打开授权页');
    expect(text(live.container)).toContain('ABCD');
    expect(text(live.container)).not.toContain('accessToken');
  });

  it('switches a stored named account and writes a key under a typed account', async () => {
    const api = writer();
    live = mount(
      <ProviderSection
        report={report()}
        loading={false}
        error={null}
        writer={api}
        onRetry={() => undefined}
      />,
    );
    const account = live.container.querySelector<HTMLButtonElement>(
      '[data-testid="settings-provider-account-anthropic-work"]',
    );
    expect(account).not.toBeNull();
    interact(() => {
      account?.click();
    });
    await flush();
    expect(api.selectProvider).toHaveBeenCalledWith('anthropic', 'claude-sonnet-4', 'work');

    const keyAccount = live.container.querySelector<HTMLInputElement>(
      '[data-testid="settings-provider-key-account"]',
    );
    const key = live.container.querySelector<HTMLInputElement>(
      '[data-testid="settings-provider-key"]',
    );
    expect(keyAccount).not.toBeNull();
    expect(key).not.toBeNull();
    if (keyAccount === null || key === null) return;
    typeInto(keyAccount, 'team-b');
    typeInto(key, 'sk-account-key');
    interact(() => {
      live?.container
        .querySelector<HTMLButtonElement>('[data-testid="settings-provider-key-submit"]')
        ?.click();
    });
    await flush();
    expect(api.setProviderKey).toHaveBeenCalledWith(
      'glm-coding-plan-key',
      'sk-account-key',
      'claude-sonnet-4',
      'team-b',
    );
    expect(text(live.container)).not.toContain('sk-account-key');
  });

  it('probes the current line and reports status and latency without a credential', async () => {
    const api = writer();
    live = mount(
      <ProviderSection
        report={report()}
        loading={false}
        error={null}
        writer={api}
        onRetry={() => undefined}
      />,
    );
    const probe = live.container.querySelector<HTMLButtonElement>(
      '[data-testid="settings-provider-probe"]',
    );
    expect(probe).not.toBeNull();
    interact(() => {
      probe?.click();
    });
    await flush();
    expect(api.probeProvider).toHaveBeenCalledWith('', 'claude-sonnet-4', '');
    const result = live.container.querySelector('[data-testid="settings-provider-probe-result"]');
    expect(result?.textContent).toContain('线路已响应');
    expect(result?.textContent).toContain('HTTP 200');
    expect(result?.textContent).toContain('12 ms');
    expect(text(live.container)).not.toContain('token');
  });

  it('says the server has no snapshot instead of drawing an empty line', () => {
    live = mount(
      <ProviderSection
        report={report({ available: false, provider: '', label: '', lines: [] })}
        loading={false}
        error={null}
        onRetry={() => undefined}
      />,
    );
    expect(text(live.container)).toContain('没有提供线路快照');
    expect(live.container.querySelector('[data-testid="settings-provider"]')).toBeNull();
  });

  it('offers a retry when the request failed and there is no report', () => {
    const retry = vi.fn();
    live = mount(
      <ProviderSection report={null} loading={false} error="network down" onRetry={retry} />,
    );
    expect(text(live.container)).toContain('network down');
    const button = live.container.querySelector<HTMLButtonElement>('button');
    expect(button).not.toBeNull();
    interact(() => {
      button?.click();
    });
    expect(retry).toHaveBeenCalledTimes(1);
  });

  it('fetches the live upstream catalog, shows declared metadata and fills a model', async () => {
    const api = writer();
    const catalog = vi.fn(async () => ({
      ok: true,
      provider: 'anthropic',
      account: '',
      status: 200,
      latencyMs: 42,
      message: '已从上游获取 2 个模型',
      truncated: false,
      models: [
        {
          id: 'claude-sonnet-4',
          name: 'Claude Sonnet 4',
          contextWindowTokens: 200000,
          maxOutputTokens: 8192,
          reasoning: true,
          reasoningEfforts: ['low', 'high'],
          capabilities: ['tools', 'vision', 'reasoning'],
          configured: true,
        },
        {
          id: 'claude-haiku-3',
          name: '',
          contextWindowTokens: 0,
          maxOutputTokens: 0,
          reasoning: false,
          reasoningEfforts: [],
          capabilities: [],
          configured: false,
        },
      ],
    }));
    live = mount(
      <ProviderSection
        report={report()}
        loading={false}
        error={null}
        writer={api}
        catalog={catalog}
        onRetry={() => undefined}
      />,
    );
    const fetch = live.container.querySelector<HTMLButtonElement>(
      '[data-testid="settings-provider-catalog"]',
    );
    expect(fetch).not.toBeNull();
    interact(() => {
      fetch?.click();
    });
    await flush();
    expect(catalog).toHaveBeenCalledWith('anthropic', '');
    const body = text(live.container);
    expect(body).toContain('已从上游获取 2 个模型');
    expect(body).toContain('claude-sonnet-4');
    expect(body).toContain('200,000');
    expect(body).toContain('8,192');
    expect(body).toContain('工具调用');
    expect(body).toContain('low');
    expect(body).toContain('能力未声明');

    const pick = live.container.querySelector<HTMLButtonElement>(
      '[data-testid="settings-provider-catalog-model-claude-haiku-3"] button',
    );
    expect(pick).not.toBeNull();
    interact(() => {
      pick?.click();
    });
    const input = live.container.querySelector<HTMLInputElement>(
      '[data-testid="settings-provider-model"]',
    );
    expect(input?.value).toBe('claude-haiku-3');
    expect(text(live.container)).toContain('已把 claude-haiku-3 填入下方模型框');
  });

  it('applies a model on the running line without asking for a restart', async () => {
    const api = writer();
    live = mount(
      <ProviderSection
        report={report()}
        loading={false}
        error={null}
        writer={api}
        onRetry={() => undefined}
      />,
    );
    const input = live.container.querySelector<HTMLInputElement>(
      '[data-testid="settings-provider-model"]',
    );
    expect(input).not.toBeNull();
    typeInto(input as HTMLInputElement, 'claude-haiku-3');
    const apply = live.container.querySelector<HTMLButtonElement>(
      '[data-testid="settings-provider-apply-model"]',
    );
    expect(apply).not.toBeNull();
    expect(apply?.disabled).toBe(false);
    interact(() => {
      apply?.click();
    });
    await flush();
    expect(api.selectModel).toHaveBeenCalledWith('claude-haiku-3');
    expect(text(live.container)).toContain('已切换到 claude-haiku-3；下一条消息生效。');
  });

  it('saves generation defaults with declared levels first and standard levels below', async () => {
    const api = writer();
    const catalog = vi.fn(async () => ({
      ok: true,
      provider: 'openai',
      account: '',
      status: 200,
      latencyMs: 5,
      message: '已从上游获取 1 个模型',
      truncated: false,
      models: [
        {
          id: 'gpt-test',
          name: '',
          contextWindowTokens: 100000,
          maxOutputTokens: 8000,
          reasoning: true,
          reasoningEfforts: ['low', 'high'],
          capabilities: ['tools', 'reasoning'],
          configured: true,
        },
      ],
    }));
    live = mount(
      <ProviderSection
        report={report({
          provider: 'openai',
          api: 'openai',
          model: 'gpt-test',
          label: 'OpenAI-compatible',
          defaults: {
            temperature: 0.2,
            topP: null,
            maxOutputTokens: 1024,
            reasoningEffort: '',
          },
        })}
        loading={false}
        error={null}
        writer={api}
        catalog={catalog}
        onRetry={() => undefined}
      />,
    );
    const fetch = live.container.querySelector<HTMLButtonElement>(
      '[data-testid="settings-provider-catalog"]',
    );
    interact(() => {
      fetch?.click();
    });
    await flush();

    const temperature = live.container.querySelector<HTMLInputElement>(
      '[data-testid="settings-provider-default-temperature"]',
    );
    const topP = live.container.querySelector<HTMLInputElement>(
      '[data-testid="settings-provider-default-top-p"]',
    );
    const maxOutput = live.container.querySelector<HTMLInputElement>(
      '[data-testid="settings-provider-default-max-output"]',
    );
    const reasoning = live.container.querySelector<HTMLSelectElement>(
      '[data-testid="settings-provider-default-reasoning"]',
    );
    expect(temperature?.value).toBe('0.2');
    expect(maxOutput?.value).toBe('1024');
    expect(reasoning?.disabled).toBe(false);
    expect(Array.from(reasoning?.options ?? []).map((option) => option.value)).toEqual([
      '',
      'low',
      'high',
      'minimal',
      'medium',
    ]);

    if (temperature !== null) typeInto(temperature, '0.5');
    if (topP !== null) typeInto(topP, '0.9');
    if (maxOutput !== null) typeInto(maxOutput, '2048');
    if (reasoning !== null) {
      interact(() => {
        reasoning.value = 'high';
        reasoning.dispatchEvent(new Event('change', { bubbles: true }));
      });
    }
    const save = live.container.querySelector<HTMLButtonElement>(
      '[data-testid="settings-provider-default-save"]',
    );
    interact(() => {
      save?.click();
    });
    await flush();

    expect(api.saveProviderDefaults).toHaveBeenCalledWith({
      provider: '',
      model: 'gpt-test',
      temperature: 0.5,
      topP: 0.9,
      maxOutputTokens: 2048,
      reasoningEffort: 'high',
    });
    expect(text(live.container)).toContain('saved; restart');
    expect(temperature?.value).toBe('0.5');
    expect(topP?.value).toBe('0.9');
    expect(maxOutput?.value).toBe('2048');
    expect(reasoning?.value).toBe('high');

    const clear = live.container.querySelector<HTMLButtonElement>(
      '[data-testid="settings-provider-default-clear"]',
    );
    interact(() => {
      clear?.click();
    });
    await flush();
    expect(api.saveProviderDefaults).toHaveBeenLastCalledWith({
      provider: '',
      model: 'gpt-test',
      temperature: null,
      topP: null,
      maxOutputTokens: 0,
      reasoningEffort: '',
    });
    expect(temperature?.value).toBe('');
    expect(maxOutput?.value).toBe('');
  });

  it('opens the reasoning select on a wire whose catalogue declares no levels', async () => {
    const catalog = vi.fn(async () => ({
      ok: true,
      provider: 'openai',
      account: '',
      status: 200,
      latencyMs: 5,
      message: 'fetched 1 model',
      truncated: false,
      models: [
        {
          id: 'deepseek-v4.1-flash',
          name: '',
          contextWindowTokens: 960000,
          maxOutputTokens: 64000,
          reasoning: true,
          reasoningEfforts: [],
          capabilities: ['tools', 'reasoning'],
          configured: true,
        },
      ],
    }));
    live = mount(
      <ProviderSection
        report={report({
          provider: 'openai',
          api: 'openai',
          model: 'deepseek-v4.1-flash',
          label: 'OpenAI-compatible',
        })}
        loading={false}
        error={null}
        writer={writer()}
        catalog={catalog}
        onRetry={() => undefined}
      />,
    );
    const fetch = live.container.querySelector<HTMLButtonElement>(
      '[data-testid="settings-provider-catalog"]',
    );
    interact(() => {
      fetch?.click();
    });
    await flush();

    const reasoning = live.container.querySelector<HTMLSelectElement>(
      '[data-testid="settings-provider-default-reasoning"]',
    );
    // A gateway that accepts the field but does not advertise levels must not
    // leave the operator with a disabled control.
    expect(reasoning?.disabled).toBe(false);
    expect(Array.from(reasoning?.options ?? []).map((option) => option.value)).toEqual([
      '',
      'minimal',
      'low',
      'medium',
      'high',
    ]);
    expect(text(live.container)).toContain('标准档位');
  });
});
