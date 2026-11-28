// The one decision this module owns: is the window wide enough for three columns?
//
// It lives in its own file, not in Workbench.tsx, because **two callers need the
// answer and only one of them needs the workbench**. App.tsx asks once at the
// top of the frame to choose between the wide layout and the single column;
// SessionView asks to decide whether to mount the workbench at all.
//
// When this lived inside Workbench.tsx, importing the hook pulled the entire
// workbench — the editor pane, the diff list, the tabs, the file tree — into the
// first-screen chunk for every reader, including every reader who never opens a
// file. Splitting it out is what lets the component be a dynamic import.
//
// `Workbench.tsx` re-exports both names so existing imports keep working; it
// must not define its own copy, because two definitions would be two answers.
import { useEffect, useState } from 'react';

/** Below this the three columns stop being usable; SessionView falls back. */
export const WIDE_QUERY = '(min-width: 1024px)';

function mediaMatches(query: string): boolean {
  if (typeof window === 'undefined') return false;
  const match = window.matchMedia;
  if (typeof match !== 'function') return false;
  return match.call(window, query).matches;
}

/**
 * True when the viewport is at least `query`. False — not true, not throwing —
 * when the environment has no matchMedia, so a test host keeps the narrow
 * layout instead of silently getting an untested wide one.
 */
export function useWideLayout(query: string = WIDE_QUERY): boolean {
  const [wide, setWide] = useState(() => mediaMatches(query));
  useEffect(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return;
    const list = window.matchMedia(query);
    setWide(list.matches);
    const sync = (): void => {
      setWide(list.matches);
    };
    list.addEventListener('change', sync);
    return () => {
      list.removeEventListener('change', sync);
    };
  }, [query]);
  return wide;
}
