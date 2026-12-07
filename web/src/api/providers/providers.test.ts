import { describe, expect, it } from 'vitest';
import {
  parseProviderMutation,
  parseProviderOAuthStart,
  parseProviderOAuthStatus,
  parseProviderProbe,
  parseProviders,
} from './providers';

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
