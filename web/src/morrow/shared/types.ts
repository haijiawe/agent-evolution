// Derived from youyuwangzi0001/Morrow@1cc508d (MIT). See ../LICENSE.
//
// 视图模型是预览壳与 Agent Evolution 真实会话之间的唯一契约（docs/18 §6）。
// 这里只有形状，没有逻辑：demo.ts 与将来的 agent-evolutionAdapter.ts 必须产出同一个
// MorrowShellModel，组件里因此不允许出现 `if (demo)`。

/** 左栏一条会话。字段是 Agent Evolution 能如实给出的那些，不是 Morrow store 的全集。 */
export interface NavSession {
  id: string;
  title: string;
  /** 分组名，左栏按它分段；Wave 1 只有「项目」「临时」两组。 */
  group: string;
  /** 运行中的会话在左栏有金色呼吸点。 */
  running?: boolean;
  /** 等待审批：点变成 rust 色，语义与 SessionHeader 的四态一致。 */
  attention?: boolean;
  /** 右侧的短标记：时间或计划进度（如 5/5）。 */
  meta?: string;
  /**
   * 已归档：这个会话不再开始新工作。
   *
   * 它**仍然出现在左栏**——归档是声明，不是删除（events-v1 §4.0）。
   * 这里只用来把标题压暗，以及让「归档」动作变成「已经归档」。
   */
  archived?: boolean;
}

export interface ExecItem {
  id: string;
  label: string;
  status: 'running' | 'done' | 'error';
}

export type MorrowMessage =
  | { kind: 'user'; id: string; text: string }
  | { kind: 'assistant'; id: string; text: string; streaming?: boolean }
  | { kind: 'thinking'; id: string; text: string; done: boolean }
  | { kind: 'exec'; id: string; title: string; status: 'running' | 'done' | 'error'; items: ExecItem[] }
  | { kind: 'plan'; id: string; done: number; total: number }
  /** 一轮的失败。日志里有 error 行就得画出来，不然界面比日志少一条事实。 */
  | { kind: 'error'; id: string; message: string; retryable?: boolean }
  /** 轮次分隔：Morrow 的对话流按轮分段，段头写「第 N 轮」。 */
  | { kind: 'turn'; id: string; turn: number };

/** 右画布的文档页。Wave 1 只有 demo 文本，PDF/Office 明确留空态。 */
export interface MorrowCanvasModel {
  open: boolean;
  width: number;
  title: string;
  tabs: Array<{ id: string; label: string; active?: boolean }>;
  document: { kind: 'html' | 'markdown' | 'text'; title: string; text?: string };
}

/** Morrow 标题栏与 SessionHeader 共用的四个状态词。 */
export type MorrowStatus = 'connecting' | 'live' | 'resync' | 'ended';

export interface MorrowComposerModel {
  disabled: boolean;
  running: boolean;
  model: string;
  mode: string;
  permission: string;
}

export interface MorrowShellModel {
  /**
   * 数据源。demo 与 agent-evolution 必须产出同一个模型；组件里出现的唯一分支是这条提示条的
   * 文案，不是布局或行为——`if (demo)` 仍然不允许出现在渲染路径里。
   */
  source: 'demo' | 'agent-evolution';
  workspace: string;
  version: string;
  sessions: NavSession[];
  activeSessionId: string | null;
  title: string;
  status: MorrowStatus;
  messages: MorrowMessage[];
  plan: { done: number; total: number } | null;
  composer: MorrowComposerModel;
  canvas: MorrowCanvasModel | null;
  /**
   * 目标徽记：这个会话在做什么。null 表示「没有目标」，是一个事实，
   * 不是空态——不画徽记比画一个空壳诚实。
   */
  goal: MorrowGoal | null;
  /**
   * 团队工作板：这台机器上 `agent-evolution team run` 留下的运行记录。
   * 空数组表示「没跑过团队」，不是「还没读」。
   */
  boards: readonly MorrowBoard[];
  /**
   * 交给操作者的文件（`present` 工具的清单）。空数组表示没有交过，
   * 不是「还没读」。
   */
  presents: readonly MorrowPresent[];
  /**
   * 定时任务（`GET /api/delivery/schedules.ts`）。空数组表示没有排过任务，
   * 不是「还没读」。
   */
  schedules: readonly MorrowSchedule[];
}

/** 与 `GET /api/delivery/schedules.ts` 的一行同形。`nextMs` 为 null 是「这条规则没有下一次」。 */
export interface MorrowSchedule {
  id: string;
  rule: string;
  prompt: string;
  nextMs: number | null;
  lastRunMs: number | null;
  runs: number;
  /** True when the panel paused it; older preview fixtures omit the field. */
  paused?: boolean;
  /** A queued manual run, when the console asked for one. */
  runRequestedMs?: number | null;
  /** registry 读坏时，服务端给的人话诊断。 */
  diagnostics: readonly string[];
}

/** 与 web/src/api/delivery/presents.ts 的 Present 同形。 */
export interface MorrowPresent {
  ts: number;
  path: string;
  size: number;
  description: string;
}

/** 与 web/src/api/collaboration/teams.ts 的 TeamBoard 同形，只带画布要显示的字段。 */
export interface MorrowBoard {
  board: string;
  team: string;
  createdAt: string | null;
  tasks: Array<{ id: string; subject: string; status: string; owner: string | null }>;
  workers: Array<{ name: string; state: 'finished' | 'failed' | 'unknown'; note: string }>;
  diagnostics: string[];
}

/** 与 web/src/api/delivery/goal.ts 的 Goal 同形，但只带标题栏要显示的字段。 */
export interface MorrowGoal {
  text: string;
  status: string;
  /** 已经是「第几轮」（rounds + 1），不是 continuations 计数。 */
  round: number;
  maxRounds: number;
}