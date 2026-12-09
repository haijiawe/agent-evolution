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
import type { WorkbenchInfo } from '../../api/core/protocol';
import { packGlyph } from '../ui/PackGlyph';
import '../../styles/shell/nav.css';
import { t as ui, workbenchDescription, workbenchName } from '../../i18n';
import { workspaceName } from './format';


export interface CreateRequest {
  workspace: string;
  workbench: string;
  model: string;
  /**
   * The approval mode chosen on this page, or an empty string when the server
   * did not expose a choice. The caller omits it in that case so the process
   * default applies instead of a mode this page invented.
   */
  approve: string;
}

export interface NewSessionPageProps {
  packs: WorkbenchInfo[];
  /** Approval modes the server lets a new session choose; empty means no choice. */
  approvals: string[];
  /** The mode a create that names none runs under. */
  defaultApprove: string;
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
export function looksAbsoluteWorkspace(value: string): boolean {
  const trimmed = value.trim();
  return trimmed !== '' && /^([A-Za-z]:[\\/]|\\\\|\/)/.test(trimmed);
}

export function canCreate(input: { pack: WorkbenchInfo | undefined; workspace: string; creating: boolean }): boolean {
  if (input.creating || input.pack === undefined) return false;
  return looksAbsoluteWorkspace(input.workspace);
}

function PackCard(props: {
  pack: WorkbenchInfo;
  selected: boolean;
  isDefault: boolean;
  onSelect: (slug: string) => void;
}) {
  const { pack, selected, isDefault } = props;
  const name = pack.builtin ? workbenchName(pack.slug, pack.name) : pack.name;
  const description = pack.description.trim() === ''
    ? ui("dyn.1d6c210a59")
    : pack.builtin
      ? workbenchDescription(pack.slug, pack.description)
      : pack.description;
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
          {packGlyph(pack)}
        </span>
        <span className="nav-card-name">{name}</span>
        {isDefault && <span className="nav-card-badge">{ui('ui.c8d09cf955')}</span>}
        <span className="nav-card-slug mono muted">{pack.slug}</span>
      </span>
      <span className="nav-card-desc">{description}</span>
    </button>
  );
}

function approvalLabel(mode: string): string {
  const key = `new.approval.${mode}`;
  const label = ui(key);
  return label === key ? mode : label;
}

function approvalHint(mode: string): string {
  const key = `new.approval.${mode}.hint`;
  const hint = ui(key);
  return hint === key ? '' : hint;
}

/**
 * describeWorkspace turns the raw input into what the create button claims it
 * will do, so an empty box is visibly "nothing will be created" rather than a
 * disabled button with no reason.
 */
export function NewSessionPage(props: NewSessionPageProps) {
  const { packs, approvals, defaultApprove, loading, error, creating, createError, workspaces, defaultSlug } = props;
  const [chosen, setChosen] = useState<string | null>(null);
  const [workspace, setWorkspace] = useState('');
  const [model, setModel] = useState('');
  const [approve, setApprove] = useState('');

  // A slug the catalog does not offer is not a choice: the server would refuse
  // it, so the page falls back to the default rather than previewing a failure.
  const picked = packs.find((pack) => pack.slug === chosen);
  const selected = picked ?? packs.find((pack) => pack.slug === defaultSlug) ?? packs[0];
  const approval = approvals.includes(approve)
    ? approve
    : approvals.includes(defaultApprove)
      ? defaultApprove
      : approvals[0] ?? '';
  const trimmed = workspace.trim();
  const workspaceInvalid = trimmed !== '' && !looksAbsoluteWorkspace(trimmed);
  const canSubmit = canCreate({ pack: selected, workspace, creating });

  const builtin = packs.filter((pack) => pack.builtin);
  const custom = packs.filter((pack) => !pack.builtin);
  // Only once the catalog has loaded: while it is loading, "no packs" is not
  // yet a fact, and saying so early would be a claim this page cannot keep.
  const emptyCatalog = !loading && error === null && packs.length === 0;

  const submit = (): void => {
    if (!canSubmit || selected === undefined) return;
    props.onCreate({ workspace: trimmed, workbench: selected.slug, model: model.trim(), approve: approval });
  };

  return (
    <section className="nav-new-page" aria-label={ui('ui.db44360cd0')}>
      <header className="nav-new-head">
        <span className="nav-new-kicker">{ui('ui.db44360cd0')}</span>
        <h1>{ui('ui.be9ac94083')}</h1>
        <p className="muted">{ui('ui.c04aa98588')}</p>
      </header>

      {loading && (
        <p className="nav-note" role="status">{ui('ui.52797eab69')}</p>
      )}

      {error !== null && (
        <div className="nav-error" role="alert">
          <p className="nav-note">{ui('ui.f0303266ab')}</p>
          <p className="nav-error-detail">{error}</p>
          <button type="button" className="nav-retry" onClick={props.onRetry}>{ui('ui.e2d53a6d3a')}</button>
        </div>
      )}

      {emptyCatalog && (
        <p className="nav-note nav-note-standalone">{ui('ui.e9b74d4761')}</p>
      )}

      {!loading && error === null && packs.length > 0 && (
        <div className="nav-new-layout">
          <div className="nav-new-main">
          {builtin.length > 0 && (
            <fieldset className="nav-pack-group">
              <legend>{ui('ui.09ceea7644')}</legend>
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
              <legend>{ui('ui.c493338e8c')}</legend>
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
            <div className="nav-field">
              <label className="nav-field-label" htmlFor="nav-workspace-input">{ui('ui.a1ff8da47d')}</label>
              <input
                id="nav-workspace-input"
                type="text"
                className="nav-input mono"
                list={workspaces.length > 0 ? LIST_ID : undefined}
                placeholder={ui('new.workspacePlaceholder')}
                value={workspace}
                aria-invalid={workspaceInvalid || undefined}
                aria-describedby="nav-workspace-hint"
                onChange={(event) => setWorkspace(event.currentTarget.value)}
              />
            </div>
            {workspaces.length > 0 && (
              <datalist id={LIST_ID}>
                {workspaces.map((path) => (
                  <option key={path} value={path} />
                ))}
              </datalist>
            )}

            <label className="nav-field">
              <span className="nav-field-label">{ui('ui.98fd0cbd9c')}</span>
              <input
                type="text"
                className="nav-input mono"
                placeholder={ui('new.modelPlaceholder')}
                value={model}
                onChange={(event) => setModel(event.currentTarget.value)}
              />
            </label>

            {approvals.length > 0 && (
              <fieldset className="nav-approval">
                <legend className="nav-field-label">{ui('new.approval')}</legend>
                <div className="nav-approval-options">
                  {approvals.map((mode) => (
                    <button
                      key={mode}
                      type="button"
                      className={`nav-approval-option${approval === mode ? ' nav-approval-option-selected' : ''}`}
                      aria-pressed={approval === mode}
                      data-approve={mode}
                      onClick={() => setApprove(mode)}
                    >
                      {approvalLabel(mode)}
                    </button>
                  ))}
                </div>
                <p className="nav-approval-hint muted">{approvalHint(approval)}</p>
                <p className="nav-approval-cap muted">{ui('new.approval.cap')}</p>
              </fieldset>
            )}

            {workspaces.length > 0 && (
              <div className="nav-workspace-recent" aria-label={ui('最近使用')}>
                <span className="nav-workspace-recent-label">{ui('最近使用')}</span>
                {workspaces.slice(0, 4).map((path) => (
                  <button
                    key={path}
                    type="button"
                    className="nav-workspace-chip mono"
                    title={path}
                    aria-label={path}
                    aria-pressed={trimmed === path}
                    onClick={() => setWorkspace(path)}
                  >
                    {workspaceName(path) || path}
                  </button>
                ))}
              </div>
            )}

            <div className="nav-form-foot">
              <button type="button" className="nav-create" disabled={!canSubmit} onClick={submit}>
                {creating ? ui("dyn.f5fd2680d8") : ui("dyn.69feaeaa1c")}
              </button>
              <span className="muted nav-form-hint" id="nav-workspace-hint">
                {selected === undefined
                  ? ui("dyn.3b4cf62a24")
                  : trimmed === ''
                    ? ui("dyn.b7b2e99bcf")
                    : workspaceInvalid
                      ? ui('ui.aecbe52138')
                      : ui("dyn.d842788e41", { v1: selected.name })}
              </span>
            </div>

            {createError !== null && (
              <p className="nav-create-error" role="alert">
                {createError}
              </p>
            )}
          </div>
          </div>

          <aside className="nav-brief" aria-label={ui('new.summary.title')}>
            <div className="nav-brief-head">
              <span className="nav-brief-title">{ui('new.summary.title')}</span>
              <span className={`nav-brief-state${canSubmit ? ' nav-brief-state-ready' : ''}`}>
                {canSubmit ? ui('new.summary.ready') : ui('new.summary.waiting')}
              </span>
            </div>
            <dl className="nav-brief-facts">
              <div className="nav-brief-fact">
                <dt>{ui('new.summary.workbench')}</dt>
                <dd>
                  {selected === undefined
                    ? ui('new.summary.empty')
                    : selected.builtin
                      ? workbenchName(selected.slug, selected.name)
                      : selected.name}
                  {selected !== undefined && <span className="muted mono"> · {selected.slug}</span>}
                </dd>
              </div>
              <div className="nav-brief-fact">
                <dt>{ui('ui.a1ff8da47d')}</dt>
                <dd className={`${trimmed === '' ? 'is-empty ' : 'is-path '}${workspaceInvalid ? 'is-invalid' : ''}`}>
                  {trimmed === '' ? ui('new.summary.empty') : trimmed}
                </dd>
              </div>
              <div className="nav-brief-fact">
                <dt>{ui('ui.98fd0cbd9c')}</dt>
                <dd className={model.trim() === '' ? 'is-empty' : undefined}>
                  {model.trim() === '' ? ui('new.modelPlaceholder') : model.trim()}
                </dd>
              </div>
              <div className="nav-brief-fact">
                <dt>{ui('new.approval')}</dt>
                <dd className={approval === '' ? 'is-empty' : undefined}>
                  {approval === '' ? ui('new.summary.empty') : approvalLabel(approval)}
                </dd>
              </div>
            </dl>
            <div className="nav-brief-foot">
              <div className="nav-brief-meter" aria-hidden="true">
                <span className={selected === undefined ? '' : 'is-good'} />
                <span className={trimmed !== '' && !workspaceInvalid ? 'is-good' : ''} />
                <span className={approvals.length === 0 || approval !== '' ? 'is-good' : ''} />
              </div>
              <span>{ui('new.summary.caption')}</span>
            </div>
          </aside>
        </div>
      )}
    </section>
  );
}
