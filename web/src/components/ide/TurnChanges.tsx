// What the agent changed, grouped by turn.
//
// The job of this pane is the question an operator actually asks — "what did it
// do just now, and where do I look?" — so the newest turn is at the top, the
// files of that turn are listed under it, and every row opens the file at the
// first line it touched.
//
// It shows the log, not a guess: turns exist only where a write reported line
// information. A turn that changed files through the shell tool is absent here,
// and the note at the top says so rather than pretending the turn was clean.

import { useEffect, useRef, useState } from 'react';
import type { TurnChangeFile, TurnChangeTurn } from '../../state/transcript/turnChanges';
import { rangeLabel } from '../../state/transcript/turnChanges';
import { t as ui } from '../../i18n';


export interface TurnChangesProps {
  /** Oldest first, as the log is read; the pane draws it newest first. */
  turns: readonly TurnChangeTurn[];
  onOpen: (path: string, line: number) => void;
  /** Turn the chat footer asked to reveal; undefined/null means no target. */
  targetTurn?: number | null;
  /** Bumps when the same footer is clicked again, so the pulse can replay. */
  focusKey?: number;
}

const MAX_CHIPS = 4;
const TARGET_PULSE_MS = 2400;

function changedText(file: TurnChangeFile): string {
  if (file.ranges.length === 0) return ui("dyn.8cc2861eb6", { v1: String(file.removed) });
  return `+${String(file.added)} −${String(file.removed)}`;
}

export function TurnChanges({ turns, onOpen, targetTurn, focusKey }: TurnChangesProps) {
  const root = useRef<HTMLDivElement | null>(null);
  const [target, setTarget] = useState<number | null>(null);

  // A click in the chat footer names a turn. Scroll that section into view and
  // pulse it once; the timer is cleared on the next click or unmount so a
  // reader who clicked three times does not accumulate three timers.
  useEffect(() => {
    if (targetTurn === undefined || targetTurn === null) return;
    const section = root.current?.querySelector<HTMLElement>(`[data-turn="${String(targetTurn)}"]`);
    if (section === null || section === undefined) return;
    section.scrollIntoView?.({ block: 'nearest' });
    setTarget(targetTurn);
    const timer = window.setTimeout(() => {
      setTarget((current) => (current === targetTurn ? null : current));
    }, TARGET_PULSE_MS);
    return () => {
      window.clearTimeout(timer);
    };
  }, [targetTurn, focusKey, turns]);

  if (turns.length === 0) {
    return (
      <div className="wb-turn-pane">
        <p className="wb-empty">{ui('ui.dc46ccbe84')}</p>
      </div>
    );
  }
  const newestFirst = [...turns].reverse();
  return (
    <div className="wb-turn-pane" ref={root}>
      <p className="wb-turn-note">{ui('ui.6d65845a0d')}</p>
      {newestFirst.map((turn) => (
        <section
          key={turn.turn}
          className={target === turn.turn ? 'wb-turn wb-turn-target' : 'wb-turn'}
          data-turn={turn.turn}
          aria-label={ui("dyn.974ac4f4f8", { v1: String(turn.turn) })}
        >
          <header className="wb-turn-head">
            <span className="wb-turn-number">{ui('ui.dae828fe4f')}{turn.turn}{ui('ui.f8880e7f2c')}</span>
            <span className="wb-turn-count">
              {turn.files.length}{ui('ui.7a1a35ace5')}{turn.added} −{turn.removed}
            </span>
          </header>
          <ul className="wb-turn-files">
            {turn.files.map((file) => (
              <li key={file.path}>
                <button
                  type="button"
                  className="wb-turn-file"
                  title={ui("dyn.9bc27c9556", { v1: file.path })}
                  onClick={() => {
                    onOpen(file.path, file.ranges[0]?.from ?? 1);
                  }}
                >
                  <span className="mono wb-turn-path">{file.path}</span>
                  <span className="wb-turn-change">{changedText(file)}</span>
                  {file.writes > 1 && <span className="wb-turn-writes">{ui('ui.9e93bdccb2')}{file.writes}{ui('ui.5e5b8169ee')}</span>}
                </button>
                {file.ranges.length > 0 && (
                  <div className="wb-turn-ranges">
                    {file.ranges.slice(0, MAX_CHIPS).map((range) => (
                      <button
                        key={`${String(range.from)}-${String(range.to)}`}
                        type="button"
                        className="wb-turn-range"
                        title={ui("dyn.36bc431357", { v1: file.path, v2: rangeLabel(range) })}
                        onClick={() => {
                          onOpen(file.path, range.from);
                        }}
                      >
                        {rangeLabel(range)}
                      </button>
                    ))}
                    {file.ranges.length > MAX_CHIPS && (
                      <span className="wb-turn-more">{ui('ui.1cb39e3827')}{file.ranges.length - MAX_CHIPS}{ui('ui.59e25af674')}</span>
                    )}
                    {file.coarse && <span className="wb-turn-more">{ui('ui.2fb1a6141c')}</span>}
                    {file.cut && <span className="wb-turn-more">{ui('ui.ef0dc12d36')}</span>}
                  </div>
                )}
              </li>
            ))}
          </ul>
        </section>
      ))}
    </div>
  );
}
