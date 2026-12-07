// The search box and its results, drawn in the left column in place of the tree.
//
// Two decisions worth stating, because both are about not lying:
//
//   * "没有匹配" is only said after the server named how many files it read. A
//     search that stopped at its cap and a search that walked the whole tree
//     both end with an empty list, and they are different facts — the first one
//     gets "结果不完整" appended, the second one does not.
//   * The box keeps its own text while the store keeps the answer. A keystroke
//     must not re-run a search across a workspace (that is a disk walk), so the
//     query is sent on Enter or on the button, never on change.
import { useState } from 'react';
import type { FormEvent } from 'react';

import type { SearchState } from '../../state/workspace/workbench';
import { fileUnit, t as ui } from '../../i18n';


export interface SearchPanelProps {
  search: SearchState | null;
  onSearch: (query: string) => void;
  onClear: () => void;
  onOpenHit: (path: string, line: number) => void;
}

export function SearchPanel({ search, onSearch, onClear, onOpenHit }: SearchPanelProps) {
  const [draft, setDraft] = useState('');

  const submit = (event: FormEvent): void => {
    event.preventDefault();
    const query = draft.trim();
    if (query === '') {
      onClear();
      return;
    }
    onSearch(query);
  };

  return (
    <div className="wb-search">
      <form className="wb-search-form" onSubmit={submit} role="search">
        <input
          className="wb-search-input"
          type="search"
          value={draft}
          placeholder={ui('ui.2b01bb6291')}
          aria-label={ui('ui.2b01bb6291')}
          spellCheck={false}
          onChange={(event) => {
            setDraft(event.target.value);
          }}
        />
        <button type="submit" className="wb-search-go">{ui('ui.f04090805c')}</button>
        {search !== null && (
          <button
            type="button"
            className="wb-search-clear"
            onClick={() => {
              setDraft('');
              onClear();
            }}
          >{ui('ui.7b15e5e8e7')}</button>
        )}
      </form>
      {search !== null && <SearchResults search={search} onOpenHit={onOpenHit} />}
    </div>
  );
}

function SearchResults({
  search,
  onOpenHit,
}: {
  search: SearchState;
  onOpenHit: (path: string, line: number) => void;
}) {
  if (search.loading) {
    return <p className="wb-empty">{ui('ui.c80b60a84b')}{search.query} …</p>;
  }
  if (search.error !== null) {
    return <p className="wb-empty wb-error">{search.error}</p>;
  }
  const answer = search.answer;
  if (answer === null) return null;
  if (answer.hits.length === 0) {
    return (
      <p className="wb-empty">{ui('ui.864a22b49a')}{answer.query}{ui('ui.c5edc0143b')}{answer.files}{ui('ui.2bbc300bf4')}{answer.truncated ? ui("dyn.c4d2778b7a") : ''}
      </p>
    );
  }
  return (
    <div className="wb-search-results">
      <p className="wb-search-count">
        {answer.hits.length}{ui('ui.adcb431939')}{answer.files}{fileUnit(answer.files)}{answer.truncated ? ui("dyn.fbd6c9e901") : ''}
      </p>
      <ul className="wb-search-list">
        {answer.hits.map((hit) => (
          <li key={`${hit.path}:${String(hit.line)}:${String(hit.column)}`}>
            <button
              type="button"
              className="wb-row wb-search-hit"
              title={`${hit.path}:${String(hit.line)}:${String(hit.column)}`}
              onClick={() => {
                onOpenHit(hit.path, hit.line);
              }}
            >
              <span className="wb-search-where">
                {hit.path}
                <span className="wb-search-line">:{String(hit.line)}</span>
              </span>
              <span className="wb-search-text">{hit.text}</span>
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}