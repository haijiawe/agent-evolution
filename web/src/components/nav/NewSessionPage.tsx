// New-session page: pick a workbench, say where, optionally name a model.
//
// Card-group shape borrowed from @deepseek-ai/dsh-client-ui-agent-preset 0.2.2-rc.5
// (README: preset cards grouped into built-in and custom, default highlighted,
// the card body selects, descriptions clamped to four lines with the full text on
// hover, MIT, Copyright (c) 2025 DeepSeek). The Creator flow, the configuration
// viewer and the analytics of that package are not borrowed; this page has no
// preset runtime behind it, only POST /api/sessions.
//
// Presentation only: packs, workspaces and every outcome arrive as props. The
// page never calls the server itself, so "creating" and "createError" are shown
// exactly as the owner reports them.
import { useState } from 'react';
import type { WorkbenchInfo } from '../../api/protocol';
import '../../styles/nav.css';

export interface CreateRequest {
  workspace: string;
  workbench: string;
  model: string;
}

export interface NewSessionPageProps {
  packs: WorkbenchInfo[];
  loading: boolean;
  error: string | null;
  creating: boolean;
  createError: string | null;
  workspaces: string[];
  defaultSlug: string;
  onCreate: (req: CreateRequest) => void;
  onRetry: () => void;
}

const LIST_ID = 'nav-recent-workspaces';

/**
 * canCreate is the one rule behind the button's disabled state: there is a pack
 * to ask for, an absolute-looking workspace and no create already in flight.
 * "Absolute-looking" is all a browser can honestly check — whether the path
 * exists is the server's answer, and it arrives as createError.
 */
export function canCreate(input: { pack: WorkbenchInfo | undefined; workspace: string; creating: boolean }): boolean {
  if (input.creating || input.pack === undefined) return false;
  const trimmed = input.workspace.trim();
  return trimmed !== '' && /^([A-Za-z]:[\\/]|\\\\|\/)/.test(trimmed);
}

function PackCard(props: {
  pack: WorkbenchInfo;
  selected: boolean;
  isDefault: boolean;
  onSelect: (slug: string) => void;
}) {
  const { pack, selected, isDefault } = props;
  const description = pack.description.trim() === '' ? '（没有描述）' : pack.description;
  return (
    <button
      type="button"
      className={`nav-card${selected ? ' nav-card-selected' : ''}`}
      aria-pressed={selected}
      data-slug={pack.slug}
      title={description}
      onClick={() => props.onSelect(pack.slug)}
    >
      <span className="nav-card-head">
        <span className="nav-card-emoji" aria-hidden="true">
          {pack.emoji === '' ? '▧' : pack.emoji}
        </span>
        <span className="nav-card-name">{pack.name}</span>
        {isDefault && <span className="nav-card-badge">默认</span>}
        <span className="nav-card-slug mono muted">{pack.slug}</span>
      </span>
      <span className="nav-card-desc">{description}</span>
    </button>
  );
}

/**
 * describeWorkspace turns the raw input into what the create button claims it
 * will do, so an empty box is visibly "nothing will be created" rather than a
 * disabled button with no reason.
 */
export function NewSessionPage(props: NewSessionPageProps) {
  const { packs, loading, error, creating, createError, workspaces, defaultSlug } = props;
  const [chosen, setChosen] = useState<string | null>(null);
  const [workspace, setWorkspace] = useState('');
  const [model, setModel] = useState('');

  // A slug the catalog does not offer is not a choice: the server would refuse
  // it, so the page falls back to the default rather than previewing a failure.
  const picked = packs.find((pack) => pack.slug === chosen);
  const selected = picked ?? packs.find((pack) => pack.slug === defaultSlug) ?? packs[0];
  const trimmed = workspace.trim();
  const canSubmit = canCreate({ pack: selected, workspace, creating });

  const builtin = packs.filter((pack) => pack.builtin);
  const custom = packs.filter((pack) => !pack.builtin);
  // Only once the catalog has loaded: while it is loading, "no packs" is not
  // yet a fact, and saying so early would be a claim this page cannot keep.
  const emptyCatalog = !loading && error === null && packs.length === 0;

  const submit = (): void => {
    if (!canSubmit || selected === undefined) return;
    props.onCreate({ workspace: trimmed, workbench: selected.slug, model: model.trim() });
  };

  return (
    <section className="nav-new-page" aria-label="新会话">
      <header className="nav-new-head">
        <h1>新会话</h1>
        <p className="muted">选一个工作台能力包，指定工作区。会话的每一步都会写进日志，之后可以随时重启接上。</p>
      </header>

      {loading && (
        <p className="nav-note" role="status">
          正在读取工作台能力包…
        </p>
      )}

      {error !== null && (
        <div className="nav-error" role="alert">
          <p className="nav-note">读不到工作台能力包</p>
          <p className="nav-error-detail">{error}</p>
          <button type="button" className="nav-retry" onClick={props.onRetry}>
            重试
          </button>
        </div>
      )}

      {emptyCatalog && (
        <p className="nav-note nav-note-standalone">
          这个服务器没有提供工作台能力包。现在创建会话会被服务端按名字拒绝，所以这里不给一个假的创建按钮。
        </p>
      )}

      {!loading && error === null && packs.length > 0 && (
        <>
          {builtin.length > 0 && (
            <fieldset className="nav-pack-group">
              <legend>内置</legend>
              <div className="nav-cards">
                {builtin.map((pack) => (
                  <PackCard
                    key={pack.slug}
                    pack={pack}
                    selected={selected?.slug === pack.slug}
                    isDefault={pack.slug === defaultSlug}
                    onSelect={setChosen}
                  />
                ))}
              </div>
            </fieldset>
          )}

          {custom.length > 0 && (
            <fieldset className="nav-pack-group">
              <legend>自定义</legend>
              <div className="nav-cards">
                {custom.map((pack) => (
                  <PackCard
                    key={pack.slug}
                    pack={pack}
                    selected={selected?.slug === pack.slug}
                    isDefault={pack.slug === defaultSlug}
                    onSelect={setChosen}
                  />
                ))}
              </div>
            </fieldset>
          )}

          <div className="nav-form">
            <label className="nav-field">
              <span className="nav-field-label">工作区</span>
              <input
                type="text"
                className="nav-input mono"
                list={workspaces.length > 0 ? LIST_ID : undefined}
                placeholder="必须是已存在的绝对路径，例如 D:\\hearth"
                value={workspace}
                onChange={(event) => setWorkspace(event.currentTarget.value)}
              />
            </label>
            {workspaces.length > 0 && (
              <datalist id={LIST_ID}>
                {workspaces.map((path) => (
                  <option key={path} value={path} />
                ))}
              </datalist>
            )}

            <label className="nav-field">
              <span className="nav-field-label">模型</span>
              <input
                type="text"
                className="nav-input mono"
                placeholder="留空用默认模型"
                value={model}
                onChange={(event) => setModel(event.currentTarget.value)}
              />
            </label>

            <div className="nav-form-foot">
              <button type="button" className="nav-create" disabled={!canSubmit} onClick={submit}>
                {creating ? '正在创建…' : '创建会话'}
              </button>
              <span className="muted nav-form-hint">
                {selected === undefined
                  ? '没有可用的工作台能力包'
                  : trimmed === ''
                    ? '先填工作区'
                    : `用 ${selected.name} 在这条路径下开会话`}
              </span>
            </div>

            {createError !== null && (
              <p className="nav-create-error" role="alert">
                {createError}
              </p>
            )}
          </div>
        </>
      )}
    </section>
  );
}
