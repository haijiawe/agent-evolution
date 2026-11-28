// The three Morrow panels promoted into the production session shell.
//
// They are deliberately behind one lazy import and one overlay: opening a
// session must not pay for the search index, the memory editor or the schedule
// registry, and none of them is part of the transcript. The preview shell keeps
// its own copy of the same components; the panel components themselves are the
// contract, so a fix lands in both.
import { useEffect, useMemo, useState } from 'react';
import type { JSX } from 'react';
import type { HearthApi } from '../api/client';
import type { ScheduleReport } from '../api/schedules';
import { MorrowMemory } from '../morrow/MorrowMemory';
import { MorrowSchedules } from '../morrow/MorrowSchedules';
import { MorrowSearch } from '../morrow/MorrowSearch';
import type { MorrowSchedule } from '../morrow/types';
import '../morrow/morrow.css';
import '../morrow/fonts';
import '../styles/session-utilities.css';

export type SessionUtilityPanel = 'search' | 'memory' | 'schedules';

export interface SessionUtilitiesProps {
  api: HearthApi;
  sessionId: string;
  /** Absolute workspace path; empty before the session detail arrives. */
  workspace: string;
  panel: SessionUtilityPanel;
  onClose(): void;
}

function failureText(failure: unknown): string {
  return failure instanceof Error ? failure.message : String(failure);
}

function titleOf(panel: SessionUtilityPanel): string {
  if (panel === 'search') return '搜索工作区';
  if (panel === 'memory') return '记忆';
  return '定时任务';
}

function LoadingPanel({
  title,
  text,
  onClose,
}: {
  title: string;
  text: string;
  onClose(): void;
}): JSX.Element {
  return (
    <section className="mo-canvas-track" aria-label={title}>
      <header className="mo-canvas-head">
        <span className="mo-canvas-title mo-truncate">{title}</span>
        <span className="mo-spacer" />
        <button type="button" className="mo-canvas-close" onClick={onClose} title="收起">
          收起
        </button>
      </header>
      <div className="mo-canvas-body">
        <p className="mo-srch-idle-title">{text}</p>
      </div>
    </section>
  );
}

function scheduleRows(report: ScheduleReport): MorrowSchedule[] {
  return report.tasks.map((task) => ({
    id: task.id,
    rule: task.rule,
    prompt: task.prompt,
    nextMs: task.nextMs,
    lastRunMs: task.lastRunMs,
    runs: task.runs,
    // Registry diagnostics belong to the file, not to one row; the panel takes
    // them as a separate prop and renders one note above the list.
    diagnostics: [],
  }));
}

function SchedulesPanel({
  api,
  sessionId,
  onClose,
}: {
  api: HearthApi;
  sessionId: string;
  onClose(): void;
}): JSX.Element {
  const [report, setReport] = useState<ScheduleReport | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    setReport(null);
    setError(null);
    api.schedules().then(
      (next) => {
        if (live) setReport(next);
      },
      (failure: unknown) => {
        if (live) setError(failureText(failure));
      },
    );
    return () => {
      live = false;
    };
  }, [api, sessionId]);

  const rows = useMemo(() => (report === null ? [] : scheduleRows(report)), [report]);

  if (error !== null) {
    return <LoadingPanel title="定时任务" text={`读不出来：${error}`} onClose={onClose} />;
  }
  if (report === null) {
    return <LoadingPanel title="定时任务" text="读取中…" onClose={onClose} />;
  }
  return (
    <MorrowSchedules
      schedules={rows}
      diagnostics={report.diagnostics}
      onClose={onClose}
    />
  );
}

export function SessionUtilities({
  api,
  sessionId,
  workspace,
  panel,
  onClose,
}: SessionUtilitiesProps): JSX.Element {
  const title = titleOf(panel);
  return (
    <div className="hs-utility-layer">
      <button
        type="button"
        className="hs-utility-scrim"
        aria-label="关闭工具面板"
        onClick={onClose}
      />
      <div
        className="morrow-root hs-utility"
        role="dialog"
        aria-modal="true"
        aria-label={title}
      >
        {panel === 'search' ? (
          <MorrowSearch
            model={{ activeSessionId: sessionId, workspace }}
            source={api}
            onClose={onClose}
          />
        ) : null}
        {panel === 'memory' ? (
          <MorrowMemory
            scope="project"
            workspace={workspace}
            source={api}
            onClose={onClose}
          />
        ) : null}
        {panel === 'schedules' ? (
          <SchedulesPanel api={api} sessionId={sessionId} onClose={onClose} />
        ) : null}
      </div>
    </div>
  );
}
