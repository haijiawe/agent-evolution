// Two views of one session terminal: the full tab in the dock, and the compact
// one under the diff. The socket and log live in `state/workspace/terminal.ts`; this file
// owns only the drawing and the input draft. Two components with two sockets
// would disagree and the server permits one run at a time anyway.
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import type { FormEvent, KeyboardEvent as ReactKeyboardEvent, MutableRefObject } from 'react';
import { TerminalStore } from '../../state/workspace/terminal';
import type { TerminalConnect, TerminalState } from '../../state/workspace/terminal';
import { t as ui } from '../../i18n';


function stateText(state: TerminalState): string {
  if (state.reconnecting) return ui('terminal.reconnecting');
  if (state.dead) return ui('status.disconnected');
  return state.running ? ui('status.running') : ui('status.idle');
}


export type {
  TerminalLink,
  TerminalConnect,
  TerminalState,
  TerminalRow,
} from '../../state/workspace/terminal';

export interface TerminalPanelProps {
  sessionId: string;
  /** Injected in tests; production uses `defaultConnect`. */
  connect?: TerminalConnect;
  /**
   * The shared per-session terminal. When App passes it, the full tab and the
   * compact dock read one socket. When absent (a test or an embedded host), this
   * panel creates and owns one itself.
   */
  store?: TerminalStore;
}

/**
 * A panel without a shared store still works: it starts its own terminal and
 * stops it on unmount, exactly the old self-contained drawer. A panel with a
 * shared store only asks it to start; App owns `stop()`.
 */
function useStore(
  shared: TerminalStore | undefined,
  sessionId: string,
  connect: TerminalConnect | undefined,
): TerminalStore {
  const own = useMemo(
    () => (shared === undefined ? new TerminalStore({ sessionId, ...(connect === undefined ? {} : { connect }) }) : null),
    [shared, sessionId, connect],
  );
  const store = shared ?? own;
  if (store === null) throw new Error('terminal store missing');

  useEffect(() => {
    store.start();
    return () => {
      if (shared === undefined) store.stop();
    };
  }, [store, shared]);

  return store;
}

function scrollToTail(node: HTMLDivElement | null, stick: MutableRefObject<boolean>): void {
  if (node === null || !stick.current) return;
  node.scrollTop = node.scrollHeight;
}

export function TerminalPanel({ sessionId, connect, store: shared }: TerminalPanelProps) {
  const store = useStore(shared, sessionId, connect);
  const state = useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
  const [draft, setDraft] = useState('');
  const logRef = useRef<HTMLDivElement | null>(null);
  /** True while the output is scrolled to the bottom; false once the reader leaves. */
  const stickRef = useRef(true);

  // Follow the tail, but never fight the reader: once they scroll up, new output
  // stops pulling them back down until they return to the bottom.
  useEffect(() => {
    scrollToTail(logRef.current, stickRef);
  }, [state.rows]);

  const sendRun = useCallback(
    (command: string): boolean => {
      const accepted = store.run(command);
      if (accepted) {
        stickRef.current = true;
        setDraft('');
      }
      return accepted;
    },
    [store],
  );

  function onLogScroll(): void {
    const node = logRef.current;
    if (node === null) return;
    // A few pixels of slack: a fractional layout leaves scrollTop just short of
    // the mathematical bottom.
    stickRef.current = node.scrollHeight - node.scrollTop - node.clientHeight < 24;
  }

  function submit(event?: FormEvent<HTMLFormElement>): void {
    if (event !== undefined) event.preventDefault();
    if (state.running || state.dead) return;
    sendRun(draft);
  }

  function onInputKeyDown(event: ReactKeyboardEvent<HTMLInputElement>): void {
    if (event.key !== 'Enter') return;
    event.preventDefault();
    submit();
  }

  function clearLog(): void {
    store.clear();
    stickRef.current = true;
  }

  return (
    <div className={'wb-term' + (state.dead ? ' is-dead' : '') + (state.rows.length === 0 ? ' is-empty' : '')}>
      <div className="wb-term-head">
        <span className="wb-term-title">{ui('ui.7f55a26d7d')}</span>
        <span className={state.dead ? 'wb-term-state is-dead' : 'wb-term-state'}>{stateText(state)}</span>
        {state.dead || state.rows.length > 0 ? (
          <div className="wb-term-actions">
            {state.rows.length > 0 ? (
              <button type="button" className="button button-ghost" onClick={clearLog}>{ui('ui.e8db7ce0cc')}</button>
            ) : null}
            {state.dead ? (
              <button
                type="button"
                className="button button-ghost wb-term-reconnect"
                onClick={() => {
                  store.reconnect();
                }}
                disabled={state.reconnecting}
              >{state.reconnecting ? ui('terminal.reconnecting') : ui('terminal.reconnect')}</button>
            ) : (
              <button
                type="button"
                className="button button-ghost"
                onClick={() => {
                  store.cancel();
                }}
                disabled={!state.running}
              >{ui('ui.44e681a374')}</button>
            )}
          </div>
        ) : null}
      </div>
      <div className="wb-term-log" ref={logRef} onScroll={onLogScroll} role="log" aria-label={ui('ui.2fb4bf22ac')}>
        {state.rows.map((row) => (
          <div key={row.id} className={`wb-term-line wb-term-${row.kind}`}>
            {row.text === '' ? '\u00a0' : row.text}
          </div>
        ))}
        {state.rows.length === 0 ? (
          <p className={state.dead ? 'wb-term-hint is-dead' : 'wb-term-hint'}>
            {state.dead ? state.notice ?? ui('dyn.3540daf5f3') : ui('ui.09e6c999d6')}
          </p>
        ) : null}
      </div>
      {state.notice !== null && !(state.dead && state.rows.length === 0) ? (
        <p className="wb-term-notice" role="alert">
          {state.notice}
        </p>
      ) : null}
      <form className="wb-term-form" onSubmit={submit}>
        <span className="wb-term-prompt" aria-hidden="true">
          $
        </span>
        <input
          className="wb-term-input"
          value={draft}
          disabled={state.running || state.dead}
          aria-label={ui('ui.cf0b5df0dd')}
          placeholder={
            state.reconnecting
              ? ui('terminal.reconnecting')
              : state.dead
                ? ui("dyn.3540daf5f3")
                : state.running
                  ? ui("dyn.6adb046768")
                  : ui("dyn.1fb8d3aa07")
          }
          spellCheck={false}
          autoComplete="off"
          onChange={(event) => {
            setDraft(event.target.value);
          }}
          onKeyDown={onInputKeyDown}
        />
        <button type="submit" className="button button-ghost" disabled={state.running || state.dead}>{ui('ui.0c3acd446f')}</button>
      </form>
    </div>
  );
}

/**
 * The compact terminal under a diff. Same store, same command line; it drops the
 * full drawer's chrome and keeps only the tail so a 212px drawer still reads.
 * App owns the store, so switching between this and the terminal tab resumes the
 * same log instead of starting a second socket.
 */
export function TerminalDock({ store }: { store: TerminalStore }) {
  const state = useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
  const [draft, setDraft] = useState('');
  const logRef = useRef<HTMLDivElement | null>(null);
  const stickRef = useRef(true);

  useEffect(() => {
    store.start();
  }, [store]);

  useEffect(() => {
    scrollToTail(logRef.current, stickRef);
  }, [state.rows]);

  const rows = state.rows.length > 200 ? state.rows.slice(state.rows.length - 200) : state.rows;

  function onLogScroll(): void {
    const node = logRef.current;
    if (node === null) return;
    stickRef.current = node.scrollHeight - node.scrollTop - node.clientHeight < 24;
  }

  function submit(event?: FormEvent<HTMLFormElement>): void {
    if (event !== undefined) event.preventDefault();
    if (state.running || state.dead) return;
    if (store.run(draft)) {
      stickRef.current = true;
      setDraft('');
    }
  }

  function onInputKeyDown(event: ReactKeyboardEvent<HTMLInputElement>): void {
    if (event.key !== 'Enter') return;
    event.preventDefault();
    submit();
  }

  return (
    <section className={'wb-term wb-term-dock' + (state.dead ? ' is-dead' : '') + (state.rows.length === 0 ? ' is-empty' : '')} aria-label={ui('ui.7f55a26d7d')}>
      <div className="wb-term-head">
        <span className="wb-term-title">{ui('ui.7f55a26d7d')}</span>
        <span className={state.dead ? 'wb-term-state is-dead' : 'wb-term-state'}>{stateText(state)}</span>
        {state.dead || state.rows.length > 0 ? (
          <div className="wb-term-actions">
            {state.rows.length > 0 ? (
              <button
                type="button"
                className="button button-ghost"
                onClick={() => {
                  store.clear();
                  stickRef.current = true;
                }}
              >{ui('ui.e8db7ce0cc')}</button>
            ) : null}
            {state.dead ? (
              <button
                type="button"
                className="button button-ghost wb-term-reconnect"
                onClick={() => {
                  store.reconnect();
                }}
                disabled={state.reconnecting}
              >{state.reconnecting ? ui('terminal.reconnecting') : ui('terminal.reconnect')}</button>
            ) : (
              <button
                type="button"
                className="button button-ghost"
                onClick={() => {
                  store.cancel();
                }}
                disabled={!state.running}
              >{ui('ui.44e681a374')}</button>
            )}
          </div>
        ) : null}
      </div>
      <div className="wb-term-log" ref={logRef} onScroll={onLogScroll} role="log" aria-label={ui('ui.2fb4bf22ac')}>
        {rows.map((row) => (
          <div key={row.id} className={`wb-term-line wb-term-${row.kind}`}>
            {row.text === '' ? '\u00a0' : row.text}
          </div>
        ))}
        {rows.length === 0 ? (
          <p className={state.dead ? 'wb-term-hint is-dead' : 'wb-term-hint'}>
            {state.dead ? state.notice ?? ui('dyn.3540daf5f3') : ui('ui.540bbaf832')}
          </p>
        ) : null}
      </div>
      {state.notice !== null && !(state.dead && rows.length === 0) ? (
        <p className="wb-term-notice" role="alert">
          {state.notice}
        </p>
      ) : null}
      <form className="wb-term-form" onSubmit={submit}>
        <span className="wb-term-prompt" aria-hidden="true">
          $
        </span>
        <input
          className="wb-term-input"
          value={draft}
          disabled={state.running || state.dead}
          aria-label={ui('ui.cf0b5df0dd')}
          placeholder={
            state.reconnecting
              ? ui('terminal.reconnecting')
              : state.dead
                ? ui("dyn.3540daf5f3")
                : state.running
                  ? ui("dyn.6adb046768")
                  : ui("dyn.1fb8d3aa07")
          }
          spellCheck={false}
          autoComplete="off"
          onChange={(event) => {
            setDraft(event.target.value);
          }}
          onKeyDown={onInputKeyDown}
        />
        <button type="submit" className="button button-ghost" disabled={state.running || state.dead}>{ui('ui.0c3acd446f')}</button>
      </form>
    </section>
  );
}
