// 智能体预设：只组合「工作台 + 模型」，不复制工作台里的提示词或工具。
//
// 设置页负责管理这份本地列表；新会话页负责套用。预设不是服务端事实，因此这里
// 没有 POST/PUT，也没有“已保存到服务器”的话术——它只写这台浏览器的 localStorage。
import { useState, useSyncExternalStore } from 'react';
import type { WorkbenchInfo } from '../../api/core/protocol';
import { workbenchName, t as ui } from '../../i18n';
import {
  MAX_AGENT_PRESETS,
  MAX_PRESET_DESCRIPTION,
  MAX_PRESET_MODEL,
  MAX_PRESET_NAME,
  agentPresetsStore,
} from '../../state/presets/agentPresets';

export interface AgentPresetsSectionProps {
  packs: readonly WorkbenchInfo[];
  loading: boolean;
  error: string | null;
  onRetry(): void;
}

interface Draft {
  /** null 表示新建；有值表示正在改这一枚。 */
  id: string | null;
  name: string;
  description: string;
  workbench: string;
  model: string;
}

function draftFor(preset: {
  id: string;
  name: string;
  description: string;
  workbench: string;
  model: string;
}): Draft {
  return {
    id: preset.id,
    name: preset.name,
    description: preset.description,
    workbench: preset.workbench,
    model: preset.model,
  };
}

export function AgentPresetsSection({ packs, loading, error, onRetry }: AgentPresetsSectionProps) {
  const store = agentPresetsStore();
  const state = useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [draftError, setDraftError] = useState<string | null>(null);
  const [confirming, setConfirming] = useState<string | null>(null);

  const known = new Set(packs.map((pack) => pack.slug));
  const catalogReady = !loading && error === null && packs.length > 0;
  const defaultId = state.defaultId;

  const startCreate = (): void => {
    setDraft({
      id: null,
      name: '',
      description: '',
      workbench: packs[0]?.slug ?? '',
      model: '',
    });
    setDraftError(null);
    setConfirming(null);
  };

  const startEdit = (preset: (typeof state.presets)[number]): void => {
    setDraft(draftFor(preset));
    setDraftError(null);
    setConfirming(null);
  };

  const closeDraft = (): void => {
    setDraft(null);
    setDraftError(null);
  };

  const save = (): void => {
    if (draft === null) return;
    const name = draft.name.trim();
    const workbench = draft.workbench.trim();
    if (name === '') {
      setDraftError(ui('settings.presets.error.name'));
      return;
    }
    if (workbench === '') {
      setDraftError(ui('settings.presets.error.workbench'));
      return;
    }
    if (!known.has(workbench)) {
      setDraftError(ui('settings.presets.error.missing'));
      return;
    }
    const input = {
      name,
      description: draft.description,
      workbench,
      model: draft.model,
    };
    const saved = draft.id === null ? store.create(input) : store.update(draft.id, input);
    if (saved === null) {
      setDraftError(ui('settings.presets.error.save'));
      return;
    }
    closeDraft();
  };

  const remove = (id: string): void => {
    store.remove(id);
    setConfirming(null);
    if (draft?.id === id) closeDraft();
  };

  return (
    <div className="settings-presets">
      <div className="settings-presets-head">
        <button
          type="button"
          className="button button-primary"
          data-testid="settings-preset-new"
          disabled={!catalogReady || draft !== null || state.presets.length >= MAX_AGENT_PRESETS}
          onClick={startCreate}
        >
          {ui('settings.presets.new')}
        </button>
      </div>

      {loading && (
        <p className="settings-note" role="status" data-testid="settings-presets-loading">
          {ui('settings.presets.loading')}
        </p>
      )}

      {!loading && error !== null && (
        <div className="settings-readonly" role="alert" data-testid="settings-presets-error">
          <p className="settings-note">{ui('settings.presets.catalogError')}</p>
          <p className="settings-preset-error mono">{error}</p>
          <div>
            <button
              type="button"
              className="button"
              data-testid="settings-presets-retry"
              onClick={onRetry}
            >
              {ui('ui.e2d53a6d3a')}
            </button>
          </div>
        </div>
      )}

      {!loading && error === null && packs.length === 0 && (
        <div className="settings-readonly" data-testid="settings-presets-no-packs">
          <p className="settings-note">{ui('settings.presets.noPacks')}</p>
        </div>
      )}

      {draft !== null && (
        <form
          className="settings-preset-editor"
          data-testid="settings-preset-editor"
          onSubmit={(event) => {
            event.preventDefault();
            save();
          }}
        >
          <div className="settings-preset-editor-head">
            <h3>{draft.id === null ? ui('settings.presets.createTitle') : ui('settings.presets.editTitle')}</h3>
            <button
              type="button"
              className="button button-ghost"
              data-testid="settings-preset-cancel"
              onClick={closeDraft}
            >
              {ui('settings.presets.cancel')}
            </button>
          </div>

          <div className="settings-preset-fields">
            <label className="settings-preset-field">
              <span className="settings-label">{ui('settings.presets.name')}</span>
              <input
                className="settings-preset-input"
                data-testid="settings-preset-name"
                maxLength={MAX_PRESET_NAME}
                placeholder={ui('settings.presets.namePlaceholder')}
                value={draft.name}
                onChange={(event) => {
                  setDraftError(null);
                  setDraft({ ...draft, name: event.currentTarget.value });
                }}
              />
            </label>

            <label className="settings-preset-field">
              <span className="settings-label">{ui('settings.presets.workbench')}</span>
              <select
                className="settings-preset-input"
                data-testid="settings-preset-workbench"
                value={draft.workbench}
                onChange={(event) => {
                  setDraftError(null);
                  setDraft({ ...draft, workbench: event.currentTarget.value });
                }}
              >
                {packs.map((pack) => (
                  <option key={pack.slug} value={pack.slug}>
                    {pack.builtin ? workbenchName(pack.slug, pack.name) : pack.name} · {pack.slug}
                  </option>
                ))}
                {draft.workbench !== '' && !known.has(draft.workbench) && (
                  <option value={draft.workbench}>{draft.workbench} · {ui('settings.presets.missing')}</option>
                )}
              </select>
            </label>

            <label className="settings-preset-field settings-preset-field-wide">
              <span className="settings-label">{ui('settings.presets.description')}</span>
              <input
                className="settings-preset-input"
                data-testid="settings-preset-description"
                maxLength={MAX_PRESET_DESCRIPTION}
                placeholder={ui('settings.presets.descriptionPlaceholder')}
                value={draft.description}
                onChange={(event) => {
                  setDraftError(null);
                  setDraft({ ...draft, description: event.currentTarget.value });
                }}
              />
            </label>

            <label className="settings-preset-field settings-preset-field-wide">
              <span className="settings-label">{ui('settings.presets.model')}</span>
              <input
                className="settings-preset-input mono"
                data-testid="settings-preset-model"
                maxLength={MAX_PRESET_MODEL}
                placeholder={ui('settings.presets.modelPlaceholder')}
                value={draft.model}
                onChange={(event) => {
                  setDraftError(null);
                  setDraft({ ...draft, model: event.currentTarget.value });
                }}
              />
            </label>
          </div>

          {draftError !== null && (
            <p className="settings-preset-error" role="alert" data-testid="settings-preset-error">
              {draftError}
            </p>
          )}

          <div className="settings-preset-editor-actions">
            <button type="submit" className="button button-primary" data-testid="settings-preset-save">
              {ui('settings.presets.save')}
            </button>
            <button
              type="button"
              className="button"
              data-testid="settings-preset-cancel-bottom"
              onClick={closeDraft}
            >
              {ui('settings.presets.cancel')}
            </button>
          </div>
        </form>
      )}

      {state.presets.length === 0 ? (
        draft === null && !loading && error === null && packs.length > 0 ? (
          <div className="settings-readonly" data-testid="settings-presets-empty">
            <p className="settings-note">{ui('settings.presets.empty')}</p>
          </div>
        ) : null
      ) : (
        <div className="settings-cards settings-preset-grid" data-testid="settings-presets-list">
          {state.presets.map((preset) => {
            const pack = packs.find((item) => item.slug === preset.workbench);
            const missing = !loading && error === null && packs.length > 0 && !known.has(preset.workbench);
            return (
              <article
                key={preset.id}
                className="settings-card settings-preset-card"
                data-testid="settings-preset-card"
                data-preset-id={preset.id}
              >
                <div className="settings-card-title">
                  <span>{preset.name}</span>
                  {defaultId === preset.id && (
                    <span className="settings-badge settings-badge-accent">{ui('settings.presets.default')}</span>
                  )}
                  {missing && <span className="settings-badge">{ui('settings.presets.missing')}</span>}
                </div>
                <p className="settings-card-text">
                  {preset.description === '' ? ui('settings.presets.noDescription') : preset.description}
                </p>
                <dl className="settings-kv settings-preset-facts">
                  <dt>{ui('settings.presets.workbench')}</dt>
                  <dd>
                    <code className="settings-pack-code">{preset.workbench}</code>
                    {pack === undefined
                      ? null
                      : ` · ${pack.builtin ? workbenchName(pack.slug, pack.name) : pack.name}`}
                  </dd>
                  <dt>{ui('settings.presets.model')}</dt>
                  <dd>{preset.model === '' ? ui('settings.presets.modelInherit') : preset.model}</dd>
                </dl>
                <div className="settings-preset-actions">
                  {defaultId === preset.id ? null : (
                    <button
                      type="button"
                      className="button"
                      data-testid="settings-preset-default"
                      data-preset-id={preset.id}
                      disabled={missing}
                      onClick={() => {
                        store.setDefault(preset.id);
                      }}
                    >
                      {ui('settings.presets.setDefault')}
                    </button>
                  )}
                  <button
                    type="button"
                    className="button"
                    data-testid="settings-preset-edit"
                    data-preset-id={preset.id}
                    disabled={draft !== null}
                    onClick={() => {
                      startEdit(preset);
                    }}
                  >
                    {ui('settings.presets.edit')}
                  </button>
                  {confirming === preset.id ? (
                    <>
                      <button
                        type="button"
                        className="button settings-preset-danger"
                        data-testid="settings-preset-confirm-delete"
                        data-preset-id={preset.id}
                        onClick={() => {
                          remove(preset.id);
                        }}
                      >
                        {ui('settings.presets.confirmDelete')}
                      </button>
                      <button
                        type="button"
                        className="button button-ghost"
                        data-testid="settings-preset-cancel-delete"
                        data-preset-id={preset.id}
                        onClick={() => {
                          setConfirming(null);
                        }}
                      >
                        {ui('settings.presets.cancel')}
                      </button>
                    </>
                  ) : (
                    <button
                      type="button"
                      className="button button-ghost"
                      data-testid="settings-preset-delete"
                      data-preset-id={preset.id}
                      onClick={() => {
                        setConfirming(preset.id);
                      }}
                    >
                      {ui('settings.presets.delete')}
                    </button>
                  )}
                </div>
              </article>
            );
          })}
        </div>
      )}
    </div>
  );
}
