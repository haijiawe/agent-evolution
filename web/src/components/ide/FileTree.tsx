// The file tree: the workspace root's listing, with directories that open in
// place.
//
// It draws exactly the three states the store keeps and never guesses at a
// fourth: a directory with no answer says so, an empty directory says it is
// empty, and a failed read shows the server's sentence. An empty root therefore
// reads as "the workspace has no files", not as silence.
//
// Sorting is the server's job (directories first, then by name) because the
// contract says so; re-sorting here would hide a server that got it wrong.
import type { DirListing, FileEntry } from '../../api/workspace/workbench';
import type { DirState } from '../../state/workspace/workbench';
import { t as ui } from '../../i18n';


export interface FileTreeProps {
  dirs: Readonly<Record<string, DirState>>;
  expanded: readonly string[];
  activePath: string | null;
  onToggleDir: (path: string) => void;
  onOpenFile: (path: string) => void;
}

/** `dir` + `name`, with the root's empty path handled in one place. */
export function joinPath(dir: string, name: string): string {
  return dir === '' ? name : `${dir}/${name}`;
}

const INDENT_PX = 12;

function Level({
  dir,
  depth,
  dirs,
  expanded,
  activePath,
  onToggleDir,
  onOpenFile,
}: FileTreeProps & { dir: string; depth: number }) {
  const state = dirs[dir];
  const listing: DirListing | null = state?.listing ?? null;
  if (listing === null) return null;
  if (listing.entries.length === 0) {
    return (
      <p className="wb-empty wb-empty-nested" style={{ paddingLeft: `${String(8 + depth * INDENT_PX)}px` }}>{ui('ui.f118e256df')}</p>
    );
  }
  return (
    <ul className="wb-tree-list">
      {listing.entries.map((entry: FileEntry) => {
        const path = joinPath(dir, entry.name);
        if (entry.kind === 'dir') {
          const isOpen = expanded.includes(path);
          const child = dirs[path];
          return (
            <li key={path}>
              <button
                type="button"
                className="wb-row wb-row-dir"
                aria-expanded={isOpen}
                title={path}
                style={{ paddingLeft: `${String(6 + depth * INDENT_PX)}px` }}
                onClick={() => {
                  onToggleDir(path);
                }}
              >
                <span className="wb-caret" aria-hidden="true">
                  {isOpen ? '▾' : '▸'}
                </span>
                <span className="wb-name">{entry.name}</span>
              </button>
              {isOpen && child?.loading === true && (
                <p className="wb-empty wb-empty-nested" style={{ paddingLeft: `${String(8 + (depth + 1) * INDENT_PX)}px` }}>{ui('ui.62e5156191')}{path}…
                </p>
              )}
              {isOpen && child?.error != null && (
                <p
                  className="wb-empty wb-empty-nested wb-error"
                  style={{ paddingLeft: `${String(8 + (depth + 1) * INDENT_PX)}px` }}
                >
                  {child.error}
                </p>
              )}
              {isOpen && child?.error == null && (
                <Level
                  dir={path}
                  depth={depth + 1}
                  dirs={dirs}
                  expanded={expanded}
                  activePath={activePath}
                  onToggleDir={onToggleDir}
                  onOpenFile={onOpenFile}
                />
              )}
            </li>
          );
        }
        const active = path === activePath;
        return (
          <li key={path}>
            <button
              type="button"
              className={active ? 'wb-row wb-row-file wb-row-active' : 'wb-row wb-row-file'}
              aria-current={active ? 'true' : undefined}
              title={entry.size === undefined ? path : ui("dyn.c3ca2bf4d5", { v1: path, v2: String(entry.size) })}
              style={{ paddingLeft: `${String(6 + depth * INDENT_PX + INDENT_PX)}px` }}
              onClick={() => {
                onOpenFile(path);
              }}
            >
              <span className="wb-name">{entry.name}</span>
            </button>
          </li>
        );
      })}
    </ul>
  );
}

export function FileTree({ dirs, expanded, activePath, onToggleDir, onOpenFile }: FileTreeProps) {
  const root = dirs[''];
  const empty = root?.listing != null && root.listing.entries.length === 0;
  return (
    <nav className="wb-tree" aria-label={ui('ui.9af6ab8e7e')}>
      <h2 className="wb-pane-head">{ui('ui.49deaf7da2')}</h2>
      {root === undefined && <p className="wb-empty">{ui('ui.d132274d3d')}</p>}
      {root?.loading === true && <p className="wb-empty">{ui('ui.5d885f0bd4')}</p>}
      {root?.error != null && <p className="wb-empty wb-error">{root.error}</p>}
      {empty && (
        <p className="wb-empty">{ui('ui.00bbaf66cd')}</p>
      )}
      {root?.listing != null && !empty && (
        <Level
          dir=""
          depth={0}
          dirs={dirs}
          expanded={expanded}
          activePath={activePath}
          onToggleDir={onToggleDir}
          onOpenFile={onOpenFile}
        />
      )}
    </nav>
  );
}