// The composer's model chip. It is a real picker in the host shell and stays a
// plain label in the static preview: a control that cannot change the running
// process would be worse than no control at all.
//
// The list is the live upstream `/models` catalogue, not a saved allowlist. A
// selection writes `config.json` and moves the runner's shared model; the next
// turn rebuilds its resident host against the new id. No restart.
import { useEffect, useRef, useState } from 'react';
import type { JSX } from 'react';
import type { ProviderCatalog, ProviderCatalogModel } from '../../api/providers/models';
import type { ModelSwitchReply } from '../../api/providers/providers';
import { t as ui } from '../../i18n';

export interface MorrowModelPickerProps {
  model: string;
  disabled?: boolean;
  /** Live upstream catalogue for the current line. */
  onLoad: () => Promise<ProviderCatalog>;
  /** Persist the id and move the runner; resolves with the id in force. */
  onSelect: (model: string) => Promise<ModelSwitchReply>;
}

function shortCount(value: number): string {
  if (value <= 0) return '—';
  if (value >= 1_000_000) {
    const millions = value / 1_000_000;
    return `${millions >= 10 ? millions.toFixed(0) : millions.toFixed(1)}M`;
  }
  if (value >= 1_000) {
    const thousands = value / 1_000;
    return `${thousands >= 10 ? thousands.toFixed(0) : thousands.toFixed(1)}K`;
  }
  return String(value);
}

function capabilities(row: ProviderCatalogModel): string[] {
  const out: string[] = [];
  if (row.capabilities.includes('tools')) out.push(ui('settings.provider.catalog.cap.tools'));
  if (row.capabilities.includes('vision')) out.push(ui('settings.provider.catalog.cap.vision'));
  if (row.capabilities.includes('reasoning')) out.push(ui('settings.provider.catalog.cap.reasoning'));
  return out;
}

export function MorrowModelPicker({
  model,
  disabled = false,
  onLoad,
  onSelect,
}: MorrowModelPickerProps): JSX.Element {
  const [open, setOpen] = useState(false);
  const [catalog, setCatalog] = useState<ProviderCatalog | null>(null);
  const [filter, setFilter] = useState('');
  const [loading, setLoading] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [status, setStatus] = useState<string | null>(null);
  const root = useRef<HTMLDivElement | null>(null);

  const load = (): void => {
    setLoading(true);
    setError(null);
    onLoad()
      .then((reply) => {
        setCatalog(reply);
        if (!reply.ok) {
          setError(reply.message || ui('morrow.composer.modelLoadFailed'));
        }
      })
      .catch((failure: unknown) => {
        setError(failure instanceof Error ? failure.message : String(failure));
      })
      .finally(() => setLoading(false));
  };

  const toggle = (): void => {
    if (disabled || saving) return;
    const next = !open;
    setOpen(next);
    setStatus(null);
    if (next && catalog === null) load();
  };

  useEffect(() => {
    if (!open) return undefined;
    const close = (event: MouseEvent): void => {
      if (root.current !== null && !root.current.contains(event.target as Node)) {
        setOpen(false);
      }
    };
    const escape = (event: KeyboardEvent): void => {
      if (event.key === 'Escape') setOpen(false);
    };
    window.addEventListener('mousedown', close);
    window.addEventListener('keydown', escape);
    return () => {
      window.removeEventListener('mousedown', close);
      window.removeEventListener('keydown', escape);
    };
  }, [open]);

  const pick = (choice: ProviderCatalogModel): void => {
    if (saving || disabled || choice.id === model) return;
    setSaving(true);
    setError(null);
    onSelect(choice.id)
      .then((reply) => {
        setStatus(ui('morrow.composer.modelSwitched', { v1: reply.model }));
        setOpen(false);
      })
      .catch((failure: unknown) => {
        setError(
          `${ui('morrow.composer.modelSwitchFailed')}: ${
            failure instanceof Error ? failure.message : String(failure)
          }`,
        );
      })
      .finally(() => setSaving(false));
  };

  const rows = (catalog?.models ?? []).filter((row) => {
    const needle = filter.trim().toLowerCase();
    if (needle === '') return true;
    return row.id.toLowerCase().includes(needle) || row.name.toLowerCase().includes(needle);
  });
  const showSearch = (catalog?.models.length ?? 0) > 6;

  return (
    <div className="composer-model-wrap" ref={root}>
      <button
        type="button"
        className="composer-model composer-model-button mo-mono"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-label={ui('morrow.composer.modelSelect')}
        title={model === '' ? ui('morrow.composer.modelSelect') : `${model} · ${ui('morrow.composer.modelSelect')}`}
        disabled={disabled || saving}
        onClick={toggle}
        data-testid="morrow-model-picker"
      >
        <span className="composer-model-name">{model === '' ? ui('morrow.composer.modelUnknown') : model}</span>
        <span className="composer-model-caret" aria-hidden="true">⌄</span>
      </button>
      <span className="mo-visually-hidden" role="status" aria-live="polite">{status ?? ''}</span>

      {open ? (
        <div className="composer-model-menu" role="dialog" aria-label={ui('morrow.composer.modelSelect')}>
          <div className="composer-model-menu-head">
            <span>{ui('settings.provider.catalog.title')}</span>
            <button
              type="button"
              className="composer-model-refresh"
              onClick={load}
              disabled={loading || saving}
              title={ui('settings.provider.catalog.reload')}
            >
              {loading ? ui('settings.provider.catalog.loading') : ui('settings.provider.catalog.reload')}
            </button>
          </div>
          <p className="composer-model-hint">{ui('morrow.composer.modelHint')}</p>

          {showSearch ? (
            <input
              type="search"
              className="composer-model-search"
              value={filter}
              placeholder={ui('settings.provider.catalog.search')}
              aria-label={ui('settings.provider.catalog.search')}
              onChange={(event) => setFilter(event.target.value)}
            />
          ) : null}

          {error === null ? null : <p className="composer-model-error" role="alert">{error}</p>}
          {loading && catalog === null ? (
            <p className="composer-model-empty">{ui('settings.provider.catalog.loading')}</p>
          ) : null}
          {!loading && catalog !== null && rows.length === 0 ? (
            <p className="composer-model-empty">
              {catalog.models.length === 0
                ? ui('settings.provider.catalog.empty')
                : ui('settings.provider.catalog.noMatch')}
            </p>
          ) : null}

          <div className="composer-model-list" role="listbox" aria-label={ui('settings.provider.catalog.title')}>
            {rows.map((row) => {
              const current = row.id === model;
              const caps = capabilities(row);
              return (
                <button
                  key={row.id}
                  type="button"
                  role="option"
                  aria-selected={current}
                  className={'composer-model-row' + (current ? ' is-current' : '')}
                  disabled={saving}
                  onClick={() => pick(row)}
                  data-testid={`morrow-model-option-${row.id}`}
                >
                  <span className="composer-model-row-head">
                    <span className="composer-model-row-id mo-mono">{row.id}</span>
                    {current ? (
                      <span className="composer-model-current">{ui('settings.provider.catalog.current')}</span>
                    ) : null}
                  </span>
                  {row.name !== '' && row.name !== row.id ? (
                    <span className="composer-model-row-name">{row.name}</span>
                  ) : null}
                  <span className="composer-model-row-meta">
                    {ui('settings.provider.catalog.context')} {shortCount(row.contextWindowTokens)}
                    <span aria-hidden="true"> · </span>
                    {ui('settings.provider.catalog.maxOutput')} {shortCount(row.maxOutputTokens)}
                    {caps.length === 0 ? null : (
                      <>
                        <span aria-hidden="true"> · </span>
                        {caps.join(' / ')}
                      </>
                    )}
                  </span>
                </button>
              );
            })}
          </div>
        </div>
      ) : null}
    </div>
  );
}
