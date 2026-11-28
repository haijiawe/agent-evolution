// Derived from youyuwangzi0001/Morrow@1cc508d (MIT). See ./LICENSE.
//
// 目标面板：标题栏那颗 .tb-goal 徽记的展开版 —— 同一个目标，更多细节。
//
// 数据是 GET /api/sessions/{id}/goal（crates/server/src/goal_route.rs），它把会话
// 日志里的三行 goal/* 折成一个 GoalView。观感与信息结构照 Morrow 的
// features/goal.tsx，但**只搬 Hearth 真有的字段**：那边的 stopReason / summary /
// nextStep / evidence / createdAt / toolCalls 在 wire 上一个都没有，照着画出来就是编。
//
// 四条规矩：
//   1. **四态不许压成三态。** 加载中、读失败、从没设过目标（{"goal": null}）、
//      有目标，是四个画面。goal: null 是一句陈述（这个会话没有目标），既不是错误
//      也不是空列表 —— 画成错误块，读者会去找一个不存在的故障。
//   2. **停止 ≠ 完成。** blocked / cancelled / exhausted 各自一句人话，绝不合并成
//      「已结束」：一个 active 但预算花完的目标，日志里还没写 goal/ended。
//   3. **nextRound 缺席是数据，不是 0。** 服务端只在该轮真会跑时给这个成员
//      （goal_route.rs 的 view()）：成员不存在就是「没有下一轮」，写 rounds + 1
//      会承诺一轮没人会跑。
//   4. **轮数是 rounds + 1。** rounds 数的是续接次数，goal/created 已经花掉第 1 轮；
//      直接用 rounds 会让每个目标早一轮，而标题栏徽记用的是同一个 currentRound()。
import { useCallback, useEffect, useState } from 'react';
import type { JSX } from 'react';
import { captureToken, HearthClient } from '../api/client';
import { currentRound, type Goal, type GoalStatus } from '../api/goal';
import type { MorrowShellModel } from './types';
import './morrow-goal.css';

/**
 * 面板用到的那一个调用。
 *
 * 不收整张 HearthApi：它要求二十多个方法，而这里只碰一个。收窄之后 MorrowShell 继续
 * 按 <MorrowGoal model={model} onClose={...} /> 调用（数据源缺省由面板自己拿页面的
 * token 现建），测试也不用为了一个方法伪造整张接口。
 */
export interface GoalApi {
  getGoal(sessionId: string): Promise<Goal | null>;
}

/** 缺省数据源：和 MorrowSearch / MorrowGit 一样，用页面的 token 现建一个客户端。 */
let sharedClient: HearthClient | null = null;
function defaultSource(): GoalApi {
  sharedClient ??= new HearthClient({ token: captureToken() });
  return sharedClient;
}

// ── 域内纯逻辑（对照参考实现的四个函数，只留下 Hearth 有数据的那些） ──

/** 状态词的人话。`unknown` 是我们的词，不是服务端的（见 api/goal.ts）。 */
export const GOAL_STATUS_LABEL: Readonly<Record<GoalStatus, string>> = {
  active: '进行中',
  complete: '已完成',
  blocked: '已阻塞',
  cancelled: '已取消',
  exhausted: '预算已用完',
  unknown: '未知状态',
};

export function goalStatusText(status: GoalStatus): string {
  return GOAL_STATUS_LABEL[status];
}

/**
 * 停下时那半句话。
 *
 * 参考实现的 goalStopReasonText 读的是 stopReason 成员，Hearth 的 GoalView 没有这个
 * 成员 —— 它把「为什么停」折进了 status。所以这个函数读 status，并且守住同一条规矩：
 * **停止不是完成**，一句话说清停在哪、以及它不算成功。
 */
export function goalStatusNote(status: GoalStatus): string {
  switch (status) {
    case 'complete':
      return '日志里写下了 goal/ended，这一轮循环不会再开新的。';
    case 'blocked':
      return '卡在需要人决定的地方；处理完才能继续，它不是完成。';
    case 'cancelled':
      return '目标被结束（记为已取消），已经生成的内容都还在；它不算完成。';
    case 'exhausted':
      return '轮次预算用完了才停的，不是把目标做完了。';
    case 'active':
      return '';
    default:
      return '这个状态的词这一版不认识，原样保留而不翻译 —— 猜一个词比空着更糟。';
  }
}

/**
 * 「第 N/M 轮」。
 *
 * 与参考实现同一个函数、同一条钳制：一轮都还没跑的预算不该显示「第 0/0 轮」，
 * 而 rounds 比 maxRounds 大的日志（手改过的）也不该画出「第 12/5 轮」。
 */
export function goalRoundText(round: number, maxRounds: number): string {
  const budget = Math.max(1, maxRounds);
  const current = Math.max(1, Math.min(round, budget));
  return '第 ' + String(current) + '/' + String(budget) + ' 轮';
}

/**
 * 预算这一行。
 *
 * 参考实现的 goalBudgetText 报的是工具调用次数、运行时长与无进展轮数 —— 那三个计数
 * Hearth 的 GoalView 一个都不给。这里只用它真有的两个数（maxRounds 与 rounds）算，
 * 不编第三个：已用的轮 = rounds + 1（goal/created 带来第一轮）。
 */
export function goalBudgetText(goal: Pick<Goal, 'rounds' | 'maxRounds'>): string {
  const budget = Math.max(1, goal.maxRounds);
  const spent = Math.max(1, Math.min(goal.rounds + 1, budget));
  return (
    '预算 ' + String(budget) + ' 轮 · 已用 ' + String(spent) + ' 轮 · 还剩 ' + String(budget - spent) + ' 轮'
  );
}

/**
 * 下一轮那句话。
 *
 * 三种情况必须说成三句话：有下一轮 / 已经结束 / 服务端没说（预算花完但日志里还没有
 * goal/ended）。最后一种最容易写错：status 仍然写着 active，而诚实的答案是「没有下一轮」。
 */
export function goalNextRoundText(goal: Goal): string {
  if (goal.nextRound !== undefined) return '第 ' + String(goal.nextRound) + ' 轮会接着跑';
  if (goal.status === 'active') {
    return '这一轮跑完不会再有下一轮：轮次预算已经花完，而日志里还没有 goal/ended。';
  }
  return '没有下一轮。';
}

// ── 进度点（搬自参考实现的 GoalProgress） ──

/**
 * 轮次进度点。
 *
 * 轮次上限最高 256，最多画 20 个点：按比例缩放，不然一个 200 轮的目标会把这一行
 * 撑成一条马赛克。aria-hidden 是必须的 —— 它下面是同一件事的文字形式。
 */
function GoalProgress({ round, maxRounds }: { round: number; maxRounds: number }): JSX.Element {
  const total = Math.max(1, Math.min(20, maxRounds));
  const scaled = maxRounds > total ? Math.ceil((round / maxRounds) * total) : round;
  const current = Math.max(1, Math.min(scaled, total));
  const segments = Array.from({ length: total }, (_, index) => {
    const state = index < current - 1 ? 'is-done' : index === current - 1 ? 'is-current' : '';
    return <span key={index} className={['mo-goal-seg', state].filter(Boolean).join(' ')} />;
  });
  return (
    <span className="mo-goal-progress" aria-hidden="true">
      {segments}
    </span>
  );
}

export interface MorrowGoalProps {
  model: MorrowShellModel;
  onClose: () => void;
  /**
   * 数据源。缺省走 client.getGoal(id)；测试注入一个假的。
   * 做成注入而不是让面板自己找数据源，是因为渲染路径只认 props（docs/18 §6）。
   */
  source?: GoalApi;
}

/**
 * 一次读取的四种结局。
 *
 * 写成判别联合而不是几个互不相干的 state：这样「读失败」与「没有目标」在类型上就是
 * 两个东西，画错的那条路要先改类型才走得通 —— 而它们的区别正是这块面板最容易被
 * 写丢的一件事。
 */
type Outcome =
  | { kind: 'loading' }
  | { kind: 'failed'; message: string }
  | { kind: 'none' }
  | { kind: 'goal'; goal: Goal };

/** 失败原文。后端的话比这里的兜底句有用，所以只要有就照抄。 */
function failureText(failure: unknown, fallback: string): string {
  if (failure instanceof Error && failure.message !== '') return failure.message;
  return fallback;
}

export function MorrowGoal({ model, onClose, source }: MorrowGoalProps): JSX.Element {
  const sessionId = model.activeSessionId;
  const [outcome, setOutcome] = useState<Outcome>({ kind: 'loading' });
  /** 重读的计数器：失败之后「再读一次」走的就是这条路，而不是再抄一份请求代码。 */
  const [reload, setReload] = useState(0);

  useEffect(() => {
    if (sessionId === null) return undefined;
    let live = true;
    setOutcome({ kind: 'loading' });
    const api = source ?? defaultSource();
    api.getGoal(sessionId).then(
      (goal) => {
        if (!live) return;
        // null 是「从没设过目标」，是一句陈述：它不是失败，也不是空列表。
        setOutcome(goal === null ? { kind: 'none' } : { kind: 'goal', goal });
      },
      (failure: unknown) => {
        if (!live) return;
        // 失败时不画空态：那会把「没读到」读成「没有目标」。
        setOutcome({ kind: 'failed', message: failureText(failure, '读取目标失败。') });
      },
    );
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
            目标属于一个会话：服务端从那个会话的日志里折出它，没有会话就没有日志可读。
          </p>
        </div>
      );
    }
    if (outcome.kind === 'loading') {
      return (
        <p className="mo-goal-loading" role="status">
          正在读取目标…
        </p>
      );
    }
    if (outcome.kind === 'failed') {
      return (
        <div className="mo-goal-error" role="status">
          <p className="mo-goal-error-title">读不到这个会话的目标</p>
          <p className="mo-goal-error-body">{outcome.message}</p>
          <p className="mo-goal-note">
            这不代表这个会话没有目标 —— 只是这一次没读到。日志读坏了（500 log_read_failed）
            与日志不存在（404 not_found）说的也是两件事。
          </p>
          <button type="button" className="mo-goal-action" onClick={retry}>
            再读一次
          </button>
        </div>
      );
    }
    if (outcome.kind === 'none') {
      return (
        <div className="mo-goal-none">
          <p className="mo-goal-none-title">这个会话从没设过目标</p>
          <p className="mo-goal-none-hint">
            服务端对这个问题的回答是 goal: null —— 那是一句陈述，不是读失败，也不是空列表。
            会话日志里一条 goal/created 都没有。
          </p>
          <p className="mo-goal-note">
            目标由操作者建立；没有目标时循环只跑你发的那一轮，不会自动续接。
          </p>
        </div>
      );
    }

    const goal = outcome.goal;
    const round = currentRound(goal);
    const note = goalStatusNote(goal.status);
    const hasNext = goal.nextRound !== undefined;
    return (
      <>
        <header className="mo-goal-head">
          <span className="mo-goal-objective">
            {goal.text === '' ? '（目标没有正文）' : goal.text}
          </span>
          <span className={'mo-goal-status is-' + goal.status} aria-live="polite">
            {goalStatusText(goal.status)}
          </span>
        </header>
        <div className="mo-goal-line">
          <span className="mo-goal-round mo-mono">{goalRoundText(round, goal.maxRounds)}</span>
          <GoalProgress round={round} maxRounds={goal.maxRounds} />
        </div>
        {note === '' ? null : <p className="mo-goal-status-note">{note}</p>}
        <dl className="mo-goal-detail">
          <div className="mo-goal-row">
            <dt className="mo-goal-label mo-mono">状态</dt>
            <dd className="mo-goal-value">{goal.status}</dd>
          </div>
          <div className={'mo-goal-row' + (hasNext ? '' : ' is-muted')}>
            <dt className="mo-goal-label mo-mono">下一轮</dt>
            <dd className="mo-goal-value">{goalNextRoundText(goal)}</dd>
          </div>
          <div className="mo-goal-row">
            <dt className="mo-goal-label mo-mono">预算</dt>
            <dd className="mo-goal-value mo-mono">{goalBudgetText(goal)}</dd>
          </div>
          <div className="mo-goal-row">
            <dt className="mo-goal-label mo-mono">目标 id</dt>
            <dd className="mo-goal-value mo-mono mo-truncate" title={goal.id}>
              {goal.id}
            </dd>
          </div>
        </dl>
        {/* 建立时间那一行参考实现有（formatGoalTime），Hearth 的 GoalView 没有时间戳：
            goal 事件写在日志里，但这条 wire 值不带 ts。所以这里只说去哪儿看，不编时间。 */}
        <p className="mo-goal-meta mo-mono">
          这条目标折自会话日志里的 goal/* 行；建立与结束的时刻要在日志里看，这条路由不带时间戳。
        </p>
      </>
    );
  };

  return (
    <section className="mo-canvas-track" aria-label="目标">
      <header className="mo-canvas-head">
        <span className="mo-canvas-title mo-truncate">目标</span>
        <span className="mo-spacer" />
        <button type="button" className="mo-canvas-close" onClick={onClose} title="收起">
          收起
        </button>
      </header>
      <div className="mo-canvas-body mo-goal-body">{body()}</div>
    </section>
  );
}
