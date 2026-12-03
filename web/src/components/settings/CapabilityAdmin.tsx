// The capabilities section's write controls: skills on disk and MCP entries in
// `config.json`.
//
// Nothing here is a guess about the machine. The lists come from the server,
// which asks the CLI; a failure is printed instead of an empty list, and a
// disabled skill still shows its directory so the operator can find the file.
import { useState } from 'react';
import type {
  McpReport,
  MutationReply,
  SkillInstallRequest,
  SkillsReport,
} from '../../api/capabilityAdmin';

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
        setNotice(reply.message || `${reply.name}: ${reply.enabled ? '已启用' : '已停用'}`);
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
    <section className="settings-capability-admin" aria-label="技能与 MCP 管理">
      {error === null ? null : (
        <p className="banner banner-error" role="alert">{error}</p>
      )}
      {notice === null ? null : <p className="settings-note" role="status">{notice}</p>}

      <details className="settings-capability-block">
        <summary>技能（安装与启停）</summary>
        <p className="settings-note">
          停用是把 <code>SKILL.md</code> 改名为 <code>SKILL.md.disabled</code>，不删除文件；
          安装是复制一个本地目录到第一个技能根。新会话才会看到变化。
        </p>
        <button type="button" className="button" onClick={loadSkills} disabled={busy !== null}>
          {busy === 'skills' ? '读取中…' : skills === null ? '读取技能列表' : '刷新技能列表'}
        </button>
        {skills === null ? null : (
          <>
            <p className="settings-note">
              根：{skills.roots.length === 0 ? '未配置' : skills.roots.join('、')}
            </p>
            <ul className="settings-capability-list">
              {skills.skills.map((skill) => (
                <li key={`${skill.root}/${skill.name}`}>
                  <code>{skill.name}</code>
                  <span className="muted">{skill.enabled ? '已启用' : '已停用'}</span>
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
                    {skill.enabled ? '停用' : '启用'}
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
            本地技能目录
            <input
              className="input"
              value={skillDir}
              placeholder="D:\\skills\\my-skill（须含 SKILL.md）"
              onChange={(event) => setSkillDir(event.target.value)}
            />
          </label>
          <button type="submit" className="button" disabled={busy !== null || skillDir.trim() === ''}>
            {busy === 'skill-install' ? '安装中…' : '安装'}
          </button>
        </form>
      </details>

      <details className="settings-capability-block">
        <summary>MCP（安装与启停）</summary>
        <p className="settings-note">
          启停只改 <code>config.json</code> 里的 <code>disabled</code>，条目和命令都保留；
          新会话才会连接或跳过它。
        </p>
        <button type="button" className="button" onClick={loadMcp} disabled={busy !== null}>
          {busy === 'mcp' ? '读取中…' : mcp === null ? '读取 MCP 列表' : '刷新 MCP 列表'}
        </button>
        {mcp === null ? null : mcp.servers.length === 0 ? (
          <p className="settings-note">config.json 里没有 MCP 服务器。</p>
        ) : (
          <ul className="settings-capability-list">
            {mcp.servers.map((server) => (
              <li key={server.name}>
                <code>{server.name}</code>
                <span className="muted">
                  {server.transport} · {server.url || server.command.join(' ')}
                </span>
                <span className={server.complete ? 'muted' : 'banner banner-error'}>
                  {server.problem || (server.complete ? '可启动' : '配置不完整')}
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
                  {server.enabled ? '停用' : '启用'}
                </button>
                <button
                  type="button"
                  className="button"
                  disabled={busy !== null}
                  onClick={() =>
                    perform(`mcp-remove:${server.name}`, () => client.removeMcp(server.name), loadMcp)
                  }
                >
                  删除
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
              setError('至少填一个启动命令或一个 HTTP URL');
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
            名称
            <input
              className="input"
              value={mcpName}
              placeholder="例如 filesystem"
              onChange={(event) => setMcpName(event.target.value)}
            />
          </label>
          <label>
            stdio 命令（空格分隔，可选）
            <input
              className="input"
              value={mcpCommand}
              placeholder="npx -y @modelcontextprotocol/server-filesystem D:\\work"
              onChange={(event) => setMcpCommand(event.target.value)}
            />
          </label>
          <label>
            或 HTTP URL
            <input
              className="input"
              value={mcpUrl}
              placeholder="https://example.com/mcp"
              onChange={(event) => setMcpUrl(event.target.value)}
            />
          </label>
          <button type="submit" className="button" disabled={busy !== null || mcpName.trim() === ''}>
            {busy === 'mcp-install' ? '写入中…' : '添加'}
          </button>
        </form>
      </details>
    </section>
  );
}
