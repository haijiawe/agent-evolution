import { describe, expect, it } from 'vitest';
import {
  parseModelDefaults,
  parseModelSwitch,
  parseCurrentModel,
  parseProviderDefaults,
  parseProviderMutation,
  parseProviderOAuthStart,
  parseProviderOAuthStatus,
  parseProviderProbe,
  parseProviders,
} from './providers';
import { parseCatalog } from './models';

describe('parseProviders', () => {
  it('reads the snapshot and marks only explicit active rows', () => {
    const report = parseProviders({
      available: true,
      provider: 'anthropic',
      label: 'Claude subscription',
      model: 'claude-sonnet-4',
      api: 'anthropic',
      endpoint: 'api.anthropic.com',
      auth: 'oauth',
      credential: 'token-file',
      contextWindowTokens: 200000,
      maxOutputTokens: 8192,
      fallback: [{ name: 'backup', provider: 'openai', model: 'gpt', auth: 'api-key' }],
      lines: [
        { id: 'anthropic', label: 'Claude', active: true },
        { id: 'openai', label: 'OpenAI', active: 'yes' },
        { id: 'missing-label' },
        { label: 'no id' },
      ],
    });
    expect(report.available).toBe(true);
    expect(report.provider).toBe('anthropic');
    expect(report.contextWindowTokens).toBe(200000);
    expect(report.fallback.map((route) => route.name)).toEqual(['backup']);
    expect(report.lines.map((line) => line.id)).toEqual(['anthropic', 'openai', 'missing-label']);
    expect(report.lines.map((line) => line.active)).toEqual([true, false, false]);
  });

  it('survives a response that is not a report at all', () => {
    for (const value of [null, undefined, 42, 'text', [], true]) {
      const report = parseProviders(value);
      expect(report.available).toBe(false);
      expect(report.provider).toBe('');
      expect(report.lines).toEqual([]);
      expect(report.fallback).toEqual([]);
    }
  });

  it('drops unlabelled routes rather than rendering an empty row', () => {
    const report = parseProviders({
      fallback: [{ provider: 'openai' }, { name: 'kept' }],
    });
    expect(report.fallback.map((route) => route.name)).toEqual(['kept']);
  });

  it('treats a negative or non-finite context window as unknown', () => {
    expect(parseProviders({ contextWindowTokens: -1 }).contextWindowTokens).toBe(0);
    expect(parseProviders({ contextWindowTokens: 'big' }).contextWindowTokens).toBe(0);
    expect(parseProviders({ maxOutputTokens: Number.POSITIVE_INFINITY }).maxOutputTokens).toBe(0);
  });
});

describe('generation defaults', () => {
  it('reads an empty row as unset instead of zero', () => {
    const defaults = parseModelDefaults({});
    expect(defaults.temperature).toBeNull();
    expect(defaults.topP).toBeNull();
    expect(defaults.maxOutputTokens).toBe(0);
    expect(defaults.reasoningEffort).toBe('');
  });

  it('reads the saved row and rejects non-finite numbers', () => {
    const defaults = parseModelDefaults({
      temperature: 0.4,
      topP: Number.POSITIVE_INFINITY,
      maxOutputTokens: 4096,
      reasoningEffort: 'high',
    });
    expect(defaults.temperature).toBe(0.4);
    expect(defaults.topP).toBeNull();
    expect(defaults.maxOutputTokens).toBe(4096);
    expect(defaults.reasoningEffort).toBe('high');

    const reply = parseProviderDefaults({
      provider: 'openai',
      model: 'm1',
      defaults: { temperature: 0.2 },
      restartRequired: true,
      message: 'saved',
    });
    expect(reply.provider).toBe('openai');
    expect(reply.model).toBe('m1');
    expect(reply.defaults.temperature).toBe(0.2);
    expect(reply.restartRequired).toBe(true);
  });
});

describe('parseModelSwitch', () => {
  it('reads the runtime flag and never invents a model id', () => {
    expect(parseModelSwitch({ model: 'glm-5.3-flash', runtime: true, message: 'switched' })).toEqual({
      model: 'glm-5.3-flash',
      runtime: true,
      message: 'switched',
    });
    expect(parseModelSwitch({ model: 7, runtime: 'yes' })).toEqual({
      model: '',
      runtime: false,
      message: '',
    });
    expect(parseCurrentModel({ model: 'glm-5.3-flash', runtime: true })).toEqual({
      model: 'glm-5.3-flash',
      runtime: true,
    });
  });
});

describe('provider write replies', () => {
  it('reads a mutation and never promotes an unknown restart flag', () => {
    const mutation = parseProviderMutation({
      provider: 'anthropic',
      label: 'Claude',
      model: 'claude',
      restartRequired: 'yes',
      message: 'written',
    });
    expect(mutation.provider).toBe('anthropic');
    expect(mutation.restartRequired).toBe(false);
    expect(mutation.message).toBe('written');
  });

  it('reads a login handle and its polled state', () => {
    expect(
      parseProviderOAuthStart({
        id: 'login-1',
        provider: 'anthropic',
        account: 'work',
        state: 'starting',
      }),
    ).toEqual({
      id: 'login-1',
      provider: 'anthropic',
      account: 'work',
      state: 'starting',
    });
    const status = parseProviderOAuthStatus({
      id: 'login-1',
      provider: 'anthropic',
      account: 'work',
      state: 'waiting',
      url: 'https://example.test',
      code: 'ABCD',
      token: 'must-not-be-read',
    });
    expect(status.url).toBe('https://example.test');
    expect(status.code).toBe('ABCD');
    expect(status.account).toBe('work');
    expect(status).not.toHaveProperty('token');
  });

  it('survives a non-object write reply', () => {
    for (const value of [null, undefined, 42, 'text', []]) {
      expect(parseProviderMutation(value).provider).toBe('');
      expect(parseProviderOAuthStatus(value).state).toBe('');
    }
  });
});

describe('parseProviderProbe', () => {
  it('keeps a failed probe failed and never reads a credential', () => {
    const failed = parseProviderProbe({
      ok: false,
      provider: 'anthropic',
      model: 'claude',
      status: 401,
      latencyMs: 8,
      message: '上游返回 HTTP 401',
      token: 'must-not-be-read',
    });
    expect(failed.ok).toBe(false);
    expect(failed.status).toBe(401);
    expect(failed.latencyMs).toBe(8);
    expect(failed).not.toHaveProperty('token');
  });

  it('does not turn a malformed answer into a passing probe', () => {
    expect(parseProviderProbe(null).ok).toBe(false);
    expect(parseProviderProbe({ ok: 'yes', latencyMs: -1 }).latencyMs).toBe(0);
  });
});

describe('parseCatalog', () => {
  it('keeps only model rows with ids and treats missing metadata as unknown', () => {
    const catalog = parseCatalog({
      ok: true,
      provider: 'anthropic',
      account: 'work',
      status: 200,
      latencyMs: 42,
      message: '2 models',
      models: [
        {
          id: 'claude-sonnet-4',
          name: 'Claude Sonnet 4',
          contextWindowTokens: 200000,
          maxOutputTokens: 8192,
          reasoning: true,
          reasoningEfforts: ['low', 'high', ''],
          capabilities: ['tools', 'vision'],
          configured: true,
        },
        { id: '', name: 'no id' },
        { id: 'claude-haiku', contextWindowTokens: -1, capabilities: [1, 'tools'] },
      ],
    });
    expect(catalog.ok).toBe(true);
    expect(catalog.models.map((model) => model.id)).toEqual([
      'claude-sonnet-4',
      'claude-haiku',
    ]);
    expect(catalog.models[0]?.reasoningEfforts).toEqual(['low', 'high']);
    expect(catalog.models[0]?.configured).toBe(true);
    expect(catalog.models[1]?.contextWindowTokens).toBe(0);
    expect(catalog.models[1]?.capabilities).toEqual(['tools']);
  });

  it('does not read a credential or invent rows from a malformed answer', () => {
    expect(parseCatalog({ ok: 'yes', token: 'must-not-be-read' })).toMatchObject({
      ok: false,
      models: [],
      truncated: false,
    });
  });
});
