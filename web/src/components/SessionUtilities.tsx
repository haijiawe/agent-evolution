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
import type { Goal } from '../api/goal';
import type { ScheduleReport } from '../api/schedules';
import { GoalPanel } from './GoalPanel';
import { MorrowMemory } from '../morrow/MorrowMemory';
import { MorrowSchedules } from '../morrow/MorrowSchedules';
import { MorrowSearch } from '../morrow/MorrowSearch';
import type { MorrowSchedule } from '../morrow/types';
import '../morrow/morrow.css';
import '../morrow/fonts';
import '../styles/session-utilities.css';
import '../styles/goal-panel.css';

export type SessionUtilityPanel = 'search' | 'memory' | 'schedules' | 'goal';

export interface SessionUtilitiesProps {
  api: HearthApi;
  sessionId: string;
  /** Absolute workspace path; empty before the session detail arrives. */
  workspace: string;
  panel: SessionUtilityPanel;
  /** The folded goal already loaded by the session view. */
  goal: Goal | null;
  onGoalChanged(goal: Goal | null): void;
  onClose(): void;
}

function failureText(failure: unknown): string {
  return failure instanceof Error ? failure.message : String(failure);
}

function titleOf(panel: SessionUtilityPanel): string {
  if (panel === 'search') return '搜索工作区';
  if (panel === 'memory') return '记忆';
  if (panel === 'goal') return '目标';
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

const SCHEDULE_PRESETS = [
  { label: '每天 09:00', rule: 'FREQ=DAILY;BYHOUR=9;BYMINUTE=0' },
  { label: '每周一 09:00', rule: 'FREQ=WEEKLY;BYDAY=MO;BYHOUR=9;BYMINUTE=0' },
  { label: '每小时', rule: 'FREQ=HOURLY;BYMINUTE=0' },
] as const;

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
  const [formOpen, setFormOpen] = useState(false);
  const [rule, setRule] = useState<string>(SCHEDULE_PRESETS[0].rule);
  const [prompt, setPrompt] = useState('');
  const [busy, setBusy] = useState(false);
  const [removingId, setRemovingId] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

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

  async function add(): Promise<void> {
    const body = prompt.trim();
    const expression = rule.trim();
    if (expression === '' || body === '') {
      setActionError('规则和提示都要填。');
      return;
    }
    setBusy(true);
    setActionError(null);
    try {
      // Tie the task to the session the operator is looking at. The server
      // keeps `target` optional; this panel is the place that chooses it.
      const next = await api.addSchedule({ rule: expression, prompt: body, target: sessionId });
      setReport(next);
      setPrompt('');
      setFormOpen(false);
    } catch (failure: unknown) {
      setActionError(failureText(failure));
    } finally {
      setBusy(false);
    }
  }

  async function remove(id: string): Promise<void> {
    setRemovingId(id);
    setActionError(null);
    try {
      setReport(await api.removeSchedule(id));
    } catch (failure: unknown) {
      setActionError(failureText(failure));
    } finally {
      setRemovingId(null);
    }
  }

  if (error !== null) {
    return <LoadingPanel title="定时任务" text={`读不出来：${error}`} onClose={onClose} />;
  }
  if (report === null) {
    return <LoadingPanel title="定时任务" text="读取中…" onClose={onClose} />;
  }

  const toolbar = (
    <div className="hs-sched-toolbar">
      {formOpen ? (
        <form
          className="hs-sched-form"
          onSubmit={(event) => {
            event.preventDefault();
            void add();
          }}
        >
          <label className="hs-sched-field">
            <span>提示</span>
            <input
              value={prompt}
              maxLength={4000}
              onChange={(event) => setPrompt(event.target.value)}
              placeholder="到点时要 agent 做什么"
              autoFocus
            />
          </label>
          <label className="hs-sched-field">
            <span>规则</span>
            <input
              className="mo-mono"
              value={rule}
              maxLength={1000}
              onChange={(event) => setRule(event.target.value)}
              placeholder="FREQ=DAILY;BYHOUR=9;BYMINUTE=0"
            />
          </label>
          <div className="hs-sched-presets" aria-label="规则预设">
            {SCHEDULE_PRESETS.map((preset) => (
              <button
                key={preset.rule}
                type="button"
                className="hs-sched-preset"
                aria-pressed={rule === preset.rule}
                onClick={() => setRule(preset.rule)}
              >
                {preset.label}
              </button>
            ))}
          </div>
          <div className="hs-sched-form-actions">
            <button type="submit" className="hs-sched-primary" disabled={busy}>
              {busy ? '创建中…' : '创建'}
            </button>
            <button
              type="button"
              className="hs-sched-cancel"
              disabled={busy}
              onClick={() => {
                setFormOpen(false);
                setActionError(null);
              }}
            >
              取消
            </button>
          </div>
        </form>
      ) : (
        <button type="button" className="hs-sched-primary" onClick={() => setFormOpen(true)}>
          新建任务
        </button>
      )}
      {actionError === null ? null : (
        <p className="hs-sched-error" role="alert">{actionError}</p>
      )}
    </div>
  );

  return (
    <MorrowSchedules
      schedules={rows}
      diagnostics={report.diagnostics}
      toolbar={toolbar}
      rowActions={(task) => (
        <button
          type="button"
          className="hs-sched-remove"
          disabled={removingId === task.id}
          onClick={() => void remove(task.id)}
          title="删除这条定时任务"
        >
          {removingId === task.id ? '删除中…' : '删除'}
        </button>
      )}
      onClose={onClose}
    />
  );
}

export function SessionUtilities({
  api,
  sessionId,
  workspace,
  panel,
  goal,
  onGoalChanged,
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
        {panel === 'goal' ? (
          <GoalPanel
            api={api}
            sessionId={sessionId}
            goal={goal}
            onChanged={onGoalChanged}
            onClose={onClose}
          />
        ) : null}
      </div>
    </div>
  );
}
