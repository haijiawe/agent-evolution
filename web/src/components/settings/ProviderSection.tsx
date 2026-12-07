// 设置页的「模型与线路」一节。
//
// 读的部分回答「现在跟谁说话、拿什么证明、出问题该看哪里」；写的部分只做三件
// 有边界的事：切到一条已有凭据的线路、给一条 API-key 线路写 key、为一条 OAuth
// 线路启动浏览器登录。三条都写在同一份 `config.json` 与同一个受保护的令牌文件里，
// 服务端说「要重启」就一定要重启——当前进程的 provider 是启动时建好的。
//
// 安全边界写在类型里：写响应没有 token 字段，OAuth 轮询只拿到 URL 和用户码，
// key 输入框在提交后立刻清空。页面不提供「把令牌贴进来」的入口。

import { useEffect, useState } from 'react';
import type { FormEvent } from 'react';
import type {
  ProviderLine,
  ProviderMutation,
  ProviderOAuthStatus,
  ProviderProbe,
  ProviderReport,
} from '../../api/providers/providers';
import type { ProviderModelsReport } from '../../api/providers/models';
import { t as ui } from '../../i18n';

/** The write half the settings page needs. `AgentEvolutionClient` satisfies it. */
export interface ProviderWriter {
  selectProvider(provider: string, model: string, account: string): Promise<ProviderMutation>;
  setProviderKey(
    provider: string,
    key: string,
    model: string,
    account: string,
  ): Promise<ProviderMutation>;
  startProviderOAuth(
    provider: string,
    account: string,
  ): Promise<{ id: string; provider: string; account: string; state: string }>;
  providerOAuthStatus(id: string): Promise<ProviderOAuthStatus>;
  probeProvider(provider: string, model: string, account: string): Promise<ProviderProbe>;
}

export interface ProviderSectionProps {
  report: ProviderReport | null;
  loading: boolean;
  error: string | null;
  onRetry(): void;
  /** Omit in a read-only embed; the panel then says it cannot write. */
  writer?: ProviderWriter;
  /** Loader for models already seen in this workspace's session logs. */
  models?: () => Promise<ProviderModelsReport>;
}

function ProviderModels({
  load,
  configured,
}: {
  load: () => Promise<ProviderModelsReport>;
  configured: string;
}) {
  const [report, setReport] = useState<ProviderModelsReport | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const run = (): void => {
    setBusy(true);
    setError(null);
    load()
      .then(setReport)
      .catch((failure: unknown) => {
        setError(failure instanceof Error ? failure.message : String(failure));
      })
      .finally(() => setBusy(false));
  };

  return (
    <section className="settings-provider-block" aria-labelledby="settings-provider-models-title">
      <h3 className="settings-group-title" id="settings-provider-models-title">
        {ui('settings.provider.models.title')}
      </h3>
      <p className="settings-note">
        {ui('settings.provider.models.hint')}
        {configured !== ''
          ? ` ${ui('settings.provider.models.configured', { v1: configured })}`
          : ''}
      </p>
      <button type="button" className="button" onClick={run} disabled={busy}>
        {busy
          ? ui('settings.provider.models.loading')
          : report === null
            ? ui('settings.provider.models.show')
            : ui('settings.provider.models.reload')}
      </button>
      {error === null ? null : (
        <p className="settings-note settings-provider-error" role="alert">{error}</p>
      )}
      {report === null ? null : report.models.length === 0 ? (
        <p className="settings-note" data-testid="settings-provider-models-empty">
          {ui('settings.provider.models.empty', {
            v1: String(report.scanned),
            v2: String(report.unreadable),
          })}
          {report.note}
        </p>
      ) : (
        <ul className="settings-provider-models" data-testid="settings-provider-models">
          {report.models.map((row) => (
            <li key={row.model}>
              <code>{row.model}</code>
              <span className="muted">
                {ui('settings.provider.models.sessions', { v1: String(row.sessions) })}
              </span>
            </li>
          ))}
        </ul>
      )}
      {report !== null && report.truncated ? (
        <p className="settings-note">{ui('settings.provider.models.truncated')}</p>
      ) : null}
    </section>
  );
}

function authLabel(value: string): string {
  switch (value) {
    case 'oauth':
      return ui('settings.provider.auth.oauth');
    case 'api-key':
      return ui('settings.provider.auth.apiKey');
    case 'workbuddy':
      return ui('settings.provider.auth.workbuddy');
    case 'primary':
      return ui('settings.provider.auth.primary');
    default:
      return value === '' ? ui('settings.provider.unknown') : value;
  }
}

function credentialLabel(value: string): string {
  switch (value) {
    case 'token-file':
      return ui('settings.provider.credential.tokenFile');
    case 'environment':
      return ui('settings.provider.credential.environment');
    case 'missing':
      return ui('settings.provider.credential.missing');
    case 'inherited':
      return ui('settings.provider.inherit');
    default:
      return value === '' ? ui('settings.provider.unknown') : value;
  }
}

function endpointLabel(value: string): string {
  return value === '' ? ui('settings.provider.endpointDynamic') : value;
}

function protocolLabel(value: string): string {
  return value === '' ? ui('settings.provider.unknown') : value;
}

function tokenCount(value: number): string {
  return value > 0 ? value.toLocaleString('en-US') : ui('settings.provider.unknown');
}

function messageOf(error: unknown, fallback: string): string {
  return error instanceof Error && error.message !== '' ? error.message : fallback;
}

function loginStateLabel(state: string): string {
  switch (state) {
    case 'starting':
      return ui('settings.provider.oauth.starting');
    case 'waiting':
      return ui('settings.provider.oauth.waiting');
    case 'done':
      return ui('settings.provider.oauth.done');
    case 'failed':
      return ui('settings.provider.oauth.failed');
    default:
      return state;
  }
}

function isOAuthLine(line: ProviderLine): boolean {
  return line.auth === 'oauth' || line.auth === 'workbuddy';
}

function accountLabel(id: string): string {
  return id === '' ? ui('settings.provider.account.default') : id;
}

/** One provider card. Callers own the read fetch; writes live here. */
export function ProviderSection({
  report,
  loading,
  error,
  onRetry,
  writer,
  models,
}: ProviderSectionProps) {
  const [model, setModel] = useState('');
  const [account, setAccount] = useState('');
  const [notice, setNotice] = useState<string | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [busy, setBusy] = useState('');
  const [keyLine, setKeyLine] = useState('');
  const [key, setKey] = useState('');
  const [login, setLogin] = useState<ProviderOAuthStatus | null>(null);
  const [probe, setProbe] = useState<ProviderProbe | null>(null);
  const [probeError, setProbeError] = useState<string | null>(null);

  useEffect(() => {
    setModel(report?.model ?? '');
  }, [report?.model, report?.provider]);

  useEffect(() => {
    // A new snapshot names the account the process started with. Do not reset
    // on every poll of the same line: the operator may be typing a new name.
    setAccount(report?.account ?? '');
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [report?.provider]);

  const apiKeyLines = (report?.lines ?? []).filter((line) => line.auth === 'api-key');
  const oauthLines = (report?.lines ?? []).filter(isOAuthLine);

  useEffect(() => {
    setKeyLine((current) =>
      apiKeyLines.some((line) => line.id === current) ? current : (apiKeyLines[0]?.id ?? ''),
    );
    // `report?.lines` is the identity that matters; the derived arrays are
    // rebuilt every render and would restart this effect forever.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [report?.lines]);

  // Poll only while a login is in flight. A done or failed job stops the timer;
  // the effect depends on the state, not the whole object, so a repeated
  // `waiting` answer does not restart it.
  useEffect(() => {
    if (writer === undefined || login === null) return;
    if (login.state === 'done' || login.state === 'failed') return;
    let live = true;
    const timer = window.setInterval(() => {
      writer.providerOAuthStatus(login.id).then(
        (next) => {
          if (!live) return;
          setLogin(next);
          if (next.state === 'done') {
            setNotice(next.message || ui('settings.provider.oauth.done'));
            setFailure(null);
          } else if (next.state === 'failed') {
            setFailure(next.message || ui('settings.provider.oauth.failed'));
          }
        },
        (pollError: unknown) => {
          if (!live) return;
          setFailure(messageOf(pollError, ui('settings.provider.oauth.failed')));
          setLogin((current) =>
            current?.id === login.id ? { ...current, state: 'failed' } : current,
          );
        },
      );
    }, 1200);
    return () => {
      live = false;
      window.clearInterval(timer);
    };
  }, [writer, login?.id, login?.state]);

  if (loading && report === null) {
    return (
      <p className="settings-note" data-testid="settings-provider-loading">
        {ui('settings.provider.loading')}
      </p>
    );
  }
  if (report === null) {
    return (
      <div className="settings-readonly" data-testid="settings-provider-error">
        <p className="settings-note">{error ?? ui('settings.provider.error')}</p>
        <button type="button" className="button button-ghost" onClick={onRetry}>
          {ui('settings.provider.retry')}
        </button>
      </div>
    );
  }
  if (!report.available) {
    return (
      <p className="settings-callout" data-testid="settings-provider-unavailable">
        {ui('settings.provider.unavailable')}
      </p>
    );
  }

  const selectedKeyLine = apiKeyLines.find((line) => line.id === keyLine);
  const disabled = busy !== '';

  async function switchLine(line: ProviderLine, targetAccount = account) {
    if (writer === undefined) return;
    setBusy(`select:${line.id}:${targetAccount}`);
    setNotice(null);
    setFailure(null);
    try {
      const result = await writer.selectProvider(
        line.id,
        model.trim(),
        targetAccount.trim(),
      );
      setNotice(result.message || ui('settings.provider.written'));
    } catch (writeError) {
      setFailure(messageOf(writeError, ui('settings.provider.writeFailed')));
    } finally {
      setBusy('');
    }
  }

  async function submitKey(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (writer === undefined || selectedKeyLine === undefined) return;
    const value = key.trim();
    if (value === '') {
      setFailure(ui('settings.provider.key.empty'));
      return;
    }
    setBusy('key');
    setNotice(null);
    setFailure(null);
    try {
      const result = await writer.setProviderKey(
        selectedKeyLine.id,
        value,
        model.trim(),
        account.trim(),
      );
      setNotice(result.message || ui('settings.provider.written'));
    } catch (writeError) {
      setFailure(messageOf(writeError, ui('settings.provider.writeFailed')));
    } finally {
      // The key is not kept in component state after the request, whether it
      // succeeded or not. A retry re-enters it.
      setKey('');
      setBusy('');
    }
  }

  async function runProbe() {
    if (writer === undefined) return;
    setBusy('probe');
    setProbe(null);
    setProbeError(null);
    setNotice(null);
    setFailure(null);
    try {
      const result = await writer.probeProvider('', model.trim(), account.trim());
      setProbe(result);
    } catch (probeFailure) {
      setProbeError(messageOf(probeFailure, ui('settings.provider.probe.failed')));
    } finally {
      setBusy('');
    }
  }

  async function beginLogin(line: ProviderLine) {    if (writer === undefined) return;
    setBusy(`oauth:${line.id}:${account}`);
    setNotice(null);
    setFailure(null);
    setLogin(null);
    try {
      const start = await writer.startProviderOAuth(line.id, account.trim());
      setLogin({
        id: start.id,
        provider: start.provider,
        account: start.account,
        state: start.state,
        url: '',
        code: '',
        message: '',
      });
      // The command prints its URL on the thread's first line; read it once now
      // instead of making the operator wait for the first poll tick.
      try {
        const status = await writer.providerOAuthStatus(start.id);
        setLogin(status);
        if (status.state === 'done') {
          setNotice(status.message || ui('settings.provider.oauth.done'));
        } else if (status.state === 'failed') {
          setFailure(status.message || ui('settings.provider.oauth.failed'));
        }
      } catch {
        // The polling effect owns the retry; a first read that arrives before
        // the login has written anything is not a failure.
      }
    } catch (loginError) {
      setFailure(messageOf(loginError, ui('settings.provider.oauth.failed')));
    } finally {
      setBusy('');
    }
  }

  return (
    <div className="settings-provider" data-testid="settings-provider">
      <div className="settings-provider-head">
        <div>
          <h3 className="settings-provider-name">{report.label || report.provider}</h3>
          <p className="settings-provider-id">{report.provider}</p>
        </div>
        <span className="settings-badge settings-badge-accent">{ui('settings.provider.running')}</span>
      </div>

      {error !== null ? (
        <p className="settings-note settings-provider-error" role="status">
          {error}
        </p>
      ) : null}

      <dl className="settings-kv settings-provider-facts">
        <dt>{ui('settings.provider.model')}</dt>
        <dd>{report.model || ui('settings.provider.unknown')}</dd>
        <dt>{ui('settings.provider.api')}</dt>
        <dd>{protocolLabel(report.api)}</dd>
        <dt>{ui('settings.provider.endpoint')}</dt>
        <dd>{endpointLabel(report.endpoint)}</dd>
        <dt>{ui('settings.provider.auth')}</dt>
        <dd>{authLabel(report.auth)}</dd>
        <dt>{ui('settings.provider.account')}</dt>
        <dd data-testid="settings-provider-account-current">
          {accountLabel(report.account)}
        </dd>
        <dt>{ui('settings.provider.credential')}</dt>
        <dd>{credentialLabel(report.credential)}</dd>
        <dt>{ui('settings.provider.context')}</dt>
        <dd>{tokenCount(report.contextWindowTokens)}</dd>
      </dl>

      {models !== undefined ? (
        <ProviderModels load={models} configured={report.model} />
      ) : null}

      <section className="settings-provider-block" aria-labelledby="settings-provider-probe-title">
        <h3 className="settings-group-title" id="settings-provider-probe-title">
          {ui('settings.provider.probe')}
        </h3>
        <p className="settings-note">{ui('settings.provider.probe.hint')}</p>
        {writer === undefined ? (
          <p className="settings-note">{ui('settings.provider.readonly')}</p>
        ) : (
          <div className="settings-provider-probe">
            <button
              type="button"
              className="button"
              data-testid="settings-provider-probe"
              disabled={busy !== ''}
              onClick={() => {
                void runProbe();
              }}
            >
              {busy === 'probe' ? ui('settings.provider.probe.running') : ui('settings.provider.probe.run')}
            </button>
            {probeError !== null ? (
              <p className="settings-note settings-provider-error" role="alert">
                {ui('settings.provider.probe.failed')}: {probeError}
              </p>
            ) : null}
            {probe !== null ? (
              <p
                className={`settings-note settings-provider-probe-result${
                  probe.ok ? ' is-ok' : ' is-error'
                }`}
                role="status"
                data-testid="settings-provider-probe-result"
              >
                <strong>{probe.ok ? ui('settings.provider.probe.ok') : ui('settings.provider.probe.failed')}</strong>
                {' · '}
                {ui('settings.provider.probe.status', {
                  v1: String(probe.status),
                  v2: String(probe.latencyMs),
                })}
                {probe.message === '' ? null : ` · ${probe.message}`}
              </p>
            ) : null}
          </div>
        )}
      </section>

      <section className="settings-provider-block" aria-labelledby="settings-provider-fallback-title">
        <h3 className="settings-group-title" id="settings-provider-fallback-title">
          {ui('settings.provider.fallback')}
        </h3>
        {report.fallback.length === 0 ? (
          <p className="settings-note">{ui('settings.provider.noFallback')}</p>
        ) : (
          <ul className="settings-list">
            {report.fallback.map((route, index) => (
              <li className="settings-list-item" key={`${route.name}-${index}`}>
                <strong>{route.name}</strong>
                <span>{route.provider}</span>
                <span className="settings-list-detail">{route.model || ui('settings.provider.inherit')}</span>
                <span className="settings-list-detail">{endpointLabel(route.endpoint)}</span>
                <span className="settings-list-detail">
                  {authLabel(route.auth)} · {credentialLabel(route.credential)}
                </span>
              </li>
            ))}
          </ul>
        )}
      </section>

      {writer === undefined ? (
        <p className="settings-callout" data-testid="settings-provider-readonly">
          {ui('settings.provider.readonly')}
        </p>
      ) : (
        <>
          <section
            className="settings-provider-write"
            data-testid="settings-provider-switch"
            aria-labelledby="settings-provider-switch-title"
          >
            <div className="settings-provider-write-head">
              <h3 className="settings-group-title" id="settings-provider-switch-title">
                {ui('settings.provider.switch')}
              </h3>
              <p className="settings-note">{ui('settings.provider.switch.hint')}</p>
            </div>
            <label className="settings-provider-field">
              <span>{ui('settings.provider.model')}</span>
              <input
                className="settings-input settings-provider-text"
                data-testid="settings-provider-model"
                value={model}
                onChange={(event) => setModel(event.target.value)}
                placeholder={report.model}
                spellCheck={false}
                autoComplete="off"
              />
            </label>
            <label className="settings-provider-field">
              <span>{ui('settings.provider.account')}</span>
              <input
                className="settings-input settings-provider-text"
                data-testid="settings-provider-account"
                value={account}
                onChange={(event) => setAccount(event.target.value)}
                placeholder={ui('settings.provider.account.placeholder')}
                spellCheck={false}
                autoComplete="off"
                disabled={disabled || !report.accountSeparated}
              />
              <span className="settings-note">
                {report.accountSeparated
                  ? ui('settings.provider.account.hint')
                  : ui('settings.provider.account.fixed')}
              </span>
            </label>

            <div data-testid="settings-provider-lines">
              <h3 className="settings-group-title">{ui('settings.provider.catalog')}</h3>
              {report.lines.length === 0 ? (
                <p className="settings-note">{ui('settings.provider.noLines')}</p>
              ) : (
                <ul className="settings-list">
                  {report.lines.map((line) => (
                    <li className="settings-list-item" key={line.id}>
                      <strong>{line.label || line.id}</strong>
                      <span className="settings-list-detail">{line.id}</span>
                      <span className="settings-list-detail">{protocolLabel(line.api)}</span>
                      <span className="settings-list-detail">{endpointLabel(line.endpoint)}</span>
                      <span className="settings-list-detail">{authLabel(line.auth)}</span>
                      {line.active ? (
                        <span className="settings-badge settings-badge-accent">
                          {ui('settings.provider.current')}
                        </span>
                      ) : null}
                      {line.accounts.length > 0 ? (
                        <span className="settings-provider-accounts">
                          {line.accounts.map((stored) => (
                            <button
                              type="button"
                              className={`settings-provider-account${
                                stored.active ? ' is-active' : ''
                              }`}
                              data-testid={`settings-provider-account-${line.id}-${
                                stored.id === '' ? 'default' : stored.id
                              }`}
                              key={stored.id === '' ? 'default' : stored.id}
                              disabled={disabled || (line.active && stored.active)}
                              onClick={() => {
                                setAccount(stored.id);
                                void switchLine(line, stored.id);
                              }}
                            >
                              {accountLabel(stored.id)}
                            </button>
                          ))}
                        </span>
                      ) : null}
                      <span className="settings-provider-line-actions">
                        {line.active ? null : (
                          <button
                            type="button"
                            className="button button-ghost"
                            data-testid={`settings-provider-switch-${line.id}`}
                            disabled={disabled}
                            onClick={() => {
                              void switchLine(line);
                            }}
                          >
                            {busy.startsWith(`select:${line.id}:`)
                              ? ui('settings.provider.switching')
                              : ui('settings.provider.switch.action')}
                          </button>
                        )}
                        {isOAuthLine(line) ? (
                          <button
                            type="button"
                            className="button button-ghost"
                            data-testid={`settings-provider-oauth-${line.id}`}
                            disabled={disabled}
                            onClick={() => {
                              void beginLogin(line);
                            }}
                          >
                            {busy.startsWith(`oauth:${line.id}:`)
                              ? ui('settings.provider.oauth.starting')
                              : ui('settings.provider.oauth.login')}
                          </button>
                        ) : null}
                      </span>
                    </li>
                  ))}
                </ul>
              )}
            </div>
          </section>

          {apiKeyLines.length > 0 ? (
            <section
              className="settings-provider-write"
              data-testid="settings-provider-key-section"
              aria-labelledby="settings-provider-key-title"
            >
              <h3 className="settings-group-title" id="settings-provider-key-title">
                {ui('settings.provider.key.title')}
              </h3>
              <p className="settings-note">{ui('settings.provider.key.hint')}</p>
              <form className="settings-provider-form" onSubmit={(event) => void submitKey(event)}>
                <label className="settings-provider-field">
                  <span>{ui('settings.provider.key.line')}</span>
                  <select
                    className="settings-input settings-provider-text"
                    data-testid="settings-provider-key-line"
                    value={keyLine}
                    onChange={(event) => setKeyLine(event.target.value)}
                    disabled={disabled}
                  >
                    {apiKeyLines.map((line) => (
                      <option key={line.id} value={line.id}>
                        {line.label || line.id}
                      </option>
                    ))}
                  </select>
                </label>
                <label className="settings-provider-field">
                  <span>{ui('settings.provider.account')}</span>
                  <input
                    className="settings-input settings-provider-text"
                    data-testid="settings-provider-key-account"
                    value={account}
                    onChange={(event) => setAccount(event.target.value)}
                    placeholder={ui('settings.provider.account.placeholder')}
                    spellCheck={false}
                    autoComplete="off"
                    disabled={disabled || !report.accountSeparated}
                  />
                </label>
                <label className="settings-provider-field">
                  <span>{ui('settings.provider.key.value')}</span>
                  <input
                    className="settings-input settings-provider-text"
                    data-testid="settings-provider-key"
                    type="password"
                    value={key}
                    onChange={(event) => setKey(event.target.value)}
                    autoComplete="off"
                    spellCheck={false}
                    placeholder={ui('settings.provider.key.placeholder')}
                  />
                </label>
                <button
                  type="submit"
                  className="button button-primary"
                  data-testid="settings-provider-key-submit"
                  disabled={disabled || key.trim() === ''}
                >
                  {busy === 'key'
                    ? ui('settings.provider.key.saving')
                    : ui('settings.provider.key.save')}
                </button>
              </form>
            </section>
          ) : null}

          {oauthLines.length > 0 ? (
            <section
              className="settings-provider-write"
              data-testid="settings-provider-oauth"
              aria-labelledby="settings-provider-oauth-title"
            >
              <h3 className="settings-group-title" id="settings-provider-oauth-title">
                {ui('settings.provider.oauth.title')}
              </h3>
              <p className="settings-note">{ui('settings.provider.oauth.hint')}</p>
              <label className="settings-provider-field">
                <span>{ui('settings.provider.account')}</span>
                <input
                  className="settings-input settings-provider-text"
                  data-testid="settings-provider-oauth-account"
                  value={account}
                  onChange={(event) => setAccount(event.target.value)}
                  placeholder={ui('settings.provider.account.placeholder')}
                  spellCheck={false}
                  autoComplete="off"
                  disabled={disabled || !report.accountSeparated}
                />
              </label>
              {login !== null ? (
                <div className="settings-provider-login" data-testid="settings-provider-oauth-status">
                  <p className="settings-note">
                    {loginStateLabel(login.state)}
                    {` · ${accountLabel(login.account)}`}
                    {login.message !== '' ? ` · ${login.message}` : ''}
                  </p>
                  {login.url !== '' ? (
                    <a
                      className="settings-provider-login-link"
                      href={login.url}
                      target="_blank"
                      rel="noreferrer"
                    >
                      {ui('settings.provider.oauth.open')}
                    </a>
                  ) : null}
                  {login.code !== '' ? (
                    <p className="settings-provider-login-code">
                      {ui('settings.provider.oauth.code')} <code>{login.code}</code>
                    </p>
                  ) : null}
                </div>
              ) : null}
            </section>
          ) : null}

          {notice !== null ? (
            <p className="settings-callout" data-testid="settings-provider-notice" role="status">
              {notice}
            </p>
          ) : null}
          {failure !== null ? (
            <p className="settings-callout settings-provider-error" data-testid="settings-provider-write-error" role="alert">
              {failure}
            </p>
          ) : null}
          <p className="settings-note">{ui('settings.provider.write.note')}</p>
        </>
      )}

      <p className="settings-note">{ui('settings.provider.note')}</p>
    </div>
  );
}
