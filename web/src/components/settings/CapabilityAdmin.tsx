// The capabilities section's write controls: skills on disk and MCP entries in
// `config.json`.
//
// Nothing here is a guess about the machine. The lists come from the server,
// which asks the CLI; a failure is printed instead of an empty list, and a
// disabled skill still shows its directory so the operator can find the file.
import { useState } from 'react';
import { t as ui } from '../../i18n';
import type {
  McpReport,
  MutationReply,
  SkillInstallRequest,
  SkillsReport,
} from '../../api/control/capabilityAdmin';

export interface CapabilityAdminClient {
  skills(): Promise<SkillsReport>;
  setSkillEnabled(name: string, enabled: boolean): Promise<MutationReply>;
  installSkill(request: SkillInstallRequest): Promise<MutationReply>;
  mcpServers(): Promise<McpReport>;
  setMcpEnabled(name: string, enabled: boolean): Promise<MutationReply>;
  installMcp(request: {
    name: string;
    transport?: string;
    command?: string[];
    url?: string;
  }): Promise<MutationReply>;
  removeMcp(name: string): Promise<MutationReply>;
}

function messageOf(value: unknown): string {
  return value instanceof Error ? value.message : String(value);
}

export function CapabilityAdmin({ client }: { client: CapabilityAdminClient }) {
  const [skills, setSkills] = useState<SkillsReport | null>(null);
  const [mcp, setMcp] = useState<McpReport | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [skillDir, setSkillDir] = useState('');
  const [mcpName, setMcpName] = useState('');
  const [mcpCommand, setMcpCommand] = useState('');
  const [mcpUrl, setMcpUrl] = useState('');

  const perform = (key: string, action: () => Promise<MutationReply>, after: () => void): void => {
    setBusy(key);
    setError(null);
    setNotice(null);
    action()
      .then((reply) => {
        setNotice(reply.message || `${reply.name}: ${reply.enabled ? ui('已启用') : ui('已停用')}`);
        after();
      })
      .catch((cause: unknown) => setError(messageOf(cause)))
      .finally(() => setBusy(null));
  };

  const loadSkills = (): void => {
    setBusy('skills');
    setError(null);
    client
      .skills()
      .then(setSkills)
      .catch((cause: unknown) => setError(messageOf(cause)))
      .finally(() => setBusy(null));
  };

  const loadMcp = (): void => {
    setBusy('mcp');
    setError(null);
    client
      .mcpServers()
      .then(setMcp)
      .catch((cause: unknown) => setError(messageOf(cause)))
      .finally(() => setBusy(null));
  };

  return (
    <section className="settings-capability-admin" aria-label={ui('cap.admin.title')}>
      {error === null ? null : (
        <p className="banner banner-error" role="alert">{error}</p>
      )}
      {notice === null ? null : <p className="settings-note" role="status">{notice}</p>}

      <details className="settings-capability-block">
        <summary>{ui('cap.skills.title')}</summary>
        <p className="settings-note">
          {ui('cap.skills.disable.prefix')} <code>SKILL.md</code>{' '}
          {ui('cap.skills.disable.middle')} <code>SKILL.md.disabled</code>
          {ui('cap.skills.disable.suffix')}
        </p>
        <button type="button" className="button" onClick={loadSkills} disabled={busy !== null}>
          {busy === 'skills'
            ? ui('cap.loading')
            : skills === null
              ? ui('cap.skills.load')
              : ui('cap.skills.refresh')}
        </button>
        {skills === null ? null : (
          <>
            <p className="settings-note">
              {ui('cap.skills.roots', {
                v1:
                  skills.roots.length === 0
                    ? ui('cap.skills.roots.none')
                    : skills.roots.join(', '),
              })}
            </p>
            <ul className="settings-capability-list">
              {skills.skills.map((skill) => (
                <li key={`${skill.root}/${skill.name}`}>
                  <code>{skill.name}</code>
                  <span className="muted">{skill.enabled ? ui('已启用') : ui('已停用')}</span>
                  <button
                    type="button"
                    className="button"
                    disabled={busy !== null}
                    onClick={() =>
                      perform(
                        `skill:${skill.name}`,
                        () => client.setSkillEnabled(skill.name, !skill.enabled),
                        loadSkills,
                      )
                    }
                  >
                    {skill.enabled ? ui('停用') : ui('启用')}
                  </button>
                </li>
              ))}
            </ul>
          </>
        )}
        <form
          className="settings-capability-form"
          onSubmit={(event) => {
            event.preventDefault();
            const from = skillDir.trim();
            if (from === '' || busy !== null) return;
            perform(
              'skill-install',
              () => client.installSkill({ from }),
              () => {
                setSkillDir('');
                loadSkills();
              },
            );
          }}
        >
          <label>
            {ui('cap.skills.dir')}
            <input
              className="input"
              value={skillDir}
              placeholder={ui('cap.skills.dir.placeholder')}
              onChange={(event) => setSkillDir(event.target.value)}
            />
          </label>
          <button type="submit" className="button" disabled={busy !== null || skillDir.trim() === ''}>
            {busy === 'skill-install' ? ui('cap.skills.installing') : ui('安装')}
          </button>
        </form>
      </details>

      <details className="settings-capability-block">
        <summary>{ui('cap.mcp.title')}</summary>
        <p className="settings-note">
          {ui('cap.mcp.toggle.prefix')} <code>config.json</code>{' '}
          {ui('cap.mcp.toggle.middle')} <code>disabled</code>
          {ui('cap.mcp.toggle.suffix')}
        </p>
        <button type="button" className="button" onClick={loadMcp} disabled={busy !== null}>
          {busy === 'mcp'
            ? ui('cap.loading')
            : mcp === null
              ? ui('cap.mcp.load')
              : ui('cap.mcp.refresh')}
        </button>
        {mcp === null ? null : mcp.servers.length === 0 ? (
          <p className="settings-note">{ui('cap.mcp.empty')}</p>
        ) : (
          <ul className="settings-capability-list">
            {mcp.servers.map((server) => (
              <li key={server.name}>
                <code>{server.name}</code>
                <span className="muted">
                  {server.transport} · {server.url || server.command.join(' ')}
                </span>
                <span className={server.complete ? 'muted' : 'banner banner-error'}>
                  {server.problem || (server.complete ? ui('cap.mcp.ready') : ui('cap.mcp.incomplete'))}
                </span>
                <button
                  type="button"
                  className="button"
                  disabled={busy !== null}
                  onClick={() =>
                    perform(
                      `mcp:${server.name}`,
                      () => client.setMcpEnabled(server.name, !server.enabled),
                      loadMcp,
                    )
                  }
                >
                  {server.enabled ? ui('停用') : ui('启用')}
                </button>
                <button
                  type="button"
                  className="button"
                  disabled={busy !== null}
                  onClick={() =>
                    perform(`mcp-remove:${server.name}`, () => client.removeMcp(server.name), loadMcp)
                  }
                >
                  {ui('删除')}
                </button>
              </li>
            ))}
          </ul>
        )}
        <form
          className="settings-capability-form"
          onSubmit={(event) => {
            event.preventDefault();
            const name = mcpName.trim();
            if (name === '' || busy !== null) return;
            const command = mcpCommand.trim() === '' ? [] : mcpCommand.trim().split(/\s+/);
            const url = mcpUrl.trim();
            if (command.length === 0 && url === '') {
              setError(ui('cap.mcp.needTarget'));
              return;
            }
            perform(
              'mcp-install',
              () =>
                client.installMcp({
                  name,
                  ...(command.length === 0 ? {} : { command }),
                  ...(url === '' ? {} : { url }),
                }),
              () => {
                setMcpName('');
                setMcpCommand('');
                setMcpUrl('');
                loadMcp();
              },
            );
          }}
        >
          <label>
            {ui('cap.mcp.name')}
            <input
              className="input"
              value={mcpName}
              placeholder={ui('cap.mcp.name.placeholder')}
              onChange={(event) => setMcpName(event.target.value)}
            />
          </label>
          <label>
            {ui('cap.mcp.command')}
            <input
              className="input"
              value={mcpCommand}
              placeholder="npx -y @modelcontextprotocol/server-filesystem D:\\work"
              onChange={(event) => setMcpCommand(event.target.value)}
            />
          </label>
          <label>
            {ui('cap.mcp.url')}
            <input
              className="input"
              value={mcpUrl}
              placeholder="https://example.com/mcp"
              onChange={(event) => setMcpUrl(event.target.value)}
            />
          </label>
          <button type="submit" className="button" disabled={busy !== null || mcpName.trim() === ''}>
            {busy === 'mcp-install' ? ui('写入中…') : ui('添加')}
          </button>
        </form>
      </details>
    </section>
  );
}
