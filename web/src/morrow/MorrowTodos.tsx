// Derived from youyuwangzi0001/Morrow@1cc508d (MIT). See ./LICENSE.
//
// 计划面板：顶部一条进度，下面是计划列表与工具活动。信息结构照 Morrow 的
// features/progress.tsx 的 ProgressDock，但只画 Hearth 两条路由真有的字段：
//   GET /api/sessions/{id}/todos    → {todos:[{text,status}], updatedAtSeq}
//   GET /api/sessions/{id}/activity → {calls:[{callId,tool,state,turn,seq}]}
//
// 四条规矩：
//   1. **四态不许压成三态。** 加载中、读失败、从没写过计划（todos 为空且
//      updatedAtSeq 为 0）、有数据，是四个画面。空列表是一句陈述，不是错误。
//   2. **读失败不能画成空列表** —— 那会把「没读到」说成「没有」。后端原文照抄。
//   3. **running 不是成功。** 日志里没有配对 result，可能是还在跑，也可能是进程
//      死了；原样写「日志里没有这次调用的结果」，不画成对勾。
//   4. 写不了的东西不装成按钮：这里只有一条重读按钮（真的会重发请求），
//      计划条目与活动条目都是文字。
import { useCallback, useEffect, useState } from 'react';
import type { JSX } from 'react';
import { captureToken, HearthClient } from '../api/client';
import type { Activity, ActivityCall, Plan, PlanItem } from '../api/client';
import type { MorrowShellModel } from './types';
import './morrow-todos.css';

/** 面板只用的两个读取调用；MorrowShell 继续按 model + onClose 调用，签名不变。 */
export interface TodosApi {
  todos(sessionId: string): Promise<Plan>;
  activity(sessionId: string, limit?: number): Promise<Activity>;
}

let sharedClient: HearthClient | null = null;
function defaultSource(): TodosApi {
  // 与 MorrowGoal / MorrowGit 一致：缺省从页面 token 现建一个客户端。
  sharedClient ??= new HearthClient({ token: captureToken() });
  return sharedClient;
}

/** 一次读取的四种结局。写成判别联合，画错那条路要先改类型才走得通。 */
type Outcome =
  | { kind: 'loading' }
  | { kind: 'failed'; message: string }
  | { kind: 'none' }
  | { kind: 'data'; plan: Plan; calls: ActivityCall[] };

/** 失败原文。后端的话比兜底句有用，所以只要有就照抄。 */
function failureText(failure: unknown, fallback: string): string {
  if (failure instanceof Error && failure.message !== '') return failure.message;
  return fallback;
}

/** 计划状态的人话和颜色档。未知词原样保留，不猜成「待办」。 */
export function todoStatusText(status: string): string {
  if (status === 'completed') return '已完成';
  if (status === 'in_progress') return '进行中';
  if (status === 'pending') return '待办';
  return status;
}

export function todoStatusClass(status: string): string {
  if (status === 'completed') return 'is-done';
  if (status === 'in_progress') return 'is-active';
  if (status === 'pending') return 'is-pending';
  return 'is-unknown';
}

/** 顶部进度：有进行中的步骤时把「3 项 · 1 进行中」也算进去，不假造完成数。 */
export function planSummary(plan: Plan): string {
  const total = plan.todos.length;
  const done = plan.todos.filter((item) => item.status === 'completed').length;
  const active = plan.todos.filter((item) => item.status === 'in_progress').length;
  const base = '第 ' + String(done) + ' / ' + String(total) + ' 步已完成';
  return active === 0 ? base : base + ' · ' + String(active) + ' 进行中';
}

/** 活动状态的人话。running 说的是「日志里没有结果」，不是「还在跑」。 */
export function activityStateText(state: string): string {
  if (state === 'ok') return '成功';
  if (state === 'error') return '失败';
  if (state === 'running') return '运行中';
  return state;
}

export interface MorrowTodosProps {
  model: MorrowShellModel;
  onClose: () => void;
  /** 数据源。缺省走页面 token 建客户端；测试注入假的，避免碰真实服务。 */
  source?: TodosApi;
}

export function MorrowTodos({ model, onClose, source }: MorrowTodosProps): JSX.Element {
  const sessionId = model.activeSessionId;
  const [outcome, setOutcome] = useState<Outcome>({ kind: 'loading' });
  // 重读计数器：失败之后「再读一次」走的就是这条路，不抄第二份请求代码。
  const [reload, setReload] = useState(0);

  useEffect(() => {
    if (sessionId === null) return undefined;
    let live = true;
    setOutcome({ kind: 'loading' });
    const api = source ?? defaultSource();
    // 两条 GET 互不依赖。分开 then/catch：一条读失败不能把另一条说成「没有」。
    const plan = api.todos(sessionId);
    const activity = api.activity(sessionId, 100);
    void Promise.allSettled([plan, activity]).then(([planResult, activityResult]) => {
      if (!live) return;
      if (planResult.status === 'rejected') {
        setOutcome({ kind: 'failed', message: failureText(planResult.reason, '读取计划失败。') });
        return;
      }
      if (activityResult.status === 'rejected') {
        setOutcome({ kind: 'failed', message: failureText(activityResult.reason, '读取工具活动失败。') });
        return;
      }
      const value: Plan = planResult.value;
      // 从没调用过 todo_write：{"todos":[],"updatedAtSeq":0} 是事实，不是错误。
      if (value.todos.length === 0 && value.updatedAtSeq === 0) {
        setOutcome({ kind: 'none' });
        return;
      }
      // 服务端已经按 seq 降序给出；这里不重排，免得两个排序键打架。
      setOutcome({ kind: 'data', plan: value, calls: activityResult.value.calls });
    });
    return () => {
      live = false;
    };
  }, [sessionId, source, reload]);

  const retry = useCallback(() => {
    setReload((n) => n + 1);
  }, []);

  const body = (): JSX.Element => {
    if (sessionId === null) {
      return (
        <div className="mo-canvas-empty">
          <p className="mo-canvas-empty-title">没有选中的会话</p>
          <p className="mo-canvas-empty-hint">
            计划属于一个会话：服务端从那个会话的日志里折出它，没有会话就没有日志可读。
          </p>
        </div>
      );
    }
    if (outcome.kind === 'loading') {
      return (
        <p className="mo-todos-loading" role="status">
          正在读取计划与工具活动…
        </p>
      );
    }
    if (outcome.kind === 'failed') {
      return (
        <div className="mo-todos-error" role="status">
          <p className="mo-todos-error-title">读不到这个会话的计划</p>
          <p className="mo-todos-error-body">{outcome.message}</p>
          <p className="mo-todos-note">
            这不代表这个会话没有计划 —— 只是这一次没读到。日志读坏了（500 log_read_failed）
            与日志不存在（404 not_found）说的是两件事。
          </p>
          <button type="button" className="mo-todos-action" onClick={retry}>
            再读一次
          </button>
        </div>
      );
    }
    if (outcome.kind === 'none') {
      return (
        <div className="mo-todos-none">
          <p className="mo-todos-none-title">这个会话还没有写过计划</p>
          <p className="mo-todos-none-hint">
            没有读到计划不是错误：日志里还没有一次带可读列表的 todo_write。
            这一句说的是「没有」，不是「没读到」。
          </p>
        </div>
      );
    }
    const { plan, calls } = outcome;
    const items: readonly PlanItem[] = plan.todos;
    const summary = items.length === 0 ? '计划已清空' : planSummary(plan);
    return (
      <div className="mo-todos-body">
        <p className="mo-todos-summary" role="status">
          {summary}
        </p>
        <span className="mo-todos-meta mo-mono">计划来自日志第 {String(plan.updatedAtSeq)} 行</span>
        <ul className="mo-todos-list">
          {items.map((item, index) => (
            <li key={index} className={'mo-todos-item ' + todoStatusClass(item.status)}>
              <span className="mo-todos-prefix mo-mono" aria-hidden="true">
                {todoStatusText(item.status)}
              </span>
              <span className="mo-todos-text mo-truncate" title={item.text}>
                {item.text}
              </span>
            </li>
          ))}
        </ul>
        <h3 className="mo-todos-section">工具活动</h3>
        {calls.length === 0 ? (
          <p className="mo-todos-activity-empty">日志里还没有工具调用。</p>
        ) : (
          <ul className="mo-todos-activity">
            {calls.map((call) => (
              <li key={call.callId} className={'mo-todos-call is-' + call.state}>
                <span className="mo-todos-tool mo-mono mo-truncate" title={call.tool}>
                  {call.tool}
                </span>
                <span className="mo-todos-state">{activityStateText(call.state)}</span>
                <span className="mo-todos-seq mo-mono">seq {String(call.seq)}</span>
                {call.state === 'running' ? (
                  <span className="mo-todos-running-note">日志里没有这次调用的结果</span>
                ) : null}
              </li>
            ))}
          </ul>
        )}
      </div>
    );
  };

  return (
    <section className="mo-canvas-track" aria-label="计划">
      <header className="mo-canvas-head">
        <span className="mo-canvas-title mo-truncate">计划</span>
        <span className="mo-spacer" />
        <button type="button" className="mo-canvas-close" onClick={onClose} title="收起">
          收起
        </button>
      </header>
      <div className="mo-canvas-body">{body()}</div>
    </section>
  );
}