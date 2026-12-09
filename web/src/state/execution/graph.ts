import { planFromArgs, type PlanItem } from '../session/plan';
import {
  isKnownEventType,
  payloadOf,
  PROTOCOL_EVENT_TYPES,
  type ApprovalDecisionPayload,
  type ApprovalRequestPayload,
  type AssistantMessagePayload,
  type Event,
  type LLMCallPayload,
  type StepEndPayload,
  type JsonValue,
  type StepStartPayload,
  type SubagentCatalogPayload,
  type ToolCallPayload,
  type ToolResultPayload,
  type TurnEndPayload,
  type TurnStartPayload,
  type UserMessagePayload,
} from '../../api/core/events';

/**
 * One node in the execution graph.
 *
 * The log is a flat sequence; this is the tree a reader can actually follow.
 * A turn owns steps, a step owns model calls and tools, and an approval or a
 * child agent hangs off the thing it belongs to. Nothing here is stored: the
 * graph is folded from the same durable events the transcript renders, so a
 * replay and a live stream cannot disagree about what happened.
 */
export type ExecutionKind =
  | 'input'
  | 'step'
  | 'llm'
  | 'tool'
  | 'approval'
  | 'subagent'
  | 'message'
  | 'error';

/**
 * `running` and `waiting` are different promises: running means the log has no
 * conclusion yet, waiting means a person has not answered. `ok` only comes from
 * an explicit success, never from an absent result.
 */
export type ExecutionState =
  | 'running'
  | 'ok'
  | 'error'
  | 'waiting'
  | 'denied'
  | 'cancelled';

export interface ExecutionNode {
  /** Stable within one fold; deterministic for the same log. */
  id: string;
  kind: ExecutionKind;
  label: string;
  detail: string;
  state: ExecutionState;
  turn: number;
  step: number;
  seq: number;
  endSeq?: number;
  callId?: string;
  tool?: string;
  childId?: string;
  model?: string;
  durationMs?: number;
  inputTokens?: number;
  outputTokens?: number;
  /**
   * Three bounded previews, not a second copy of the log.
   *
   * `detail` stays the one-line summary every surface already uses. These add
   * the parts a reader needs to understand a step: what went in, what came back,
   * and what the model was thinking. They are capped so a 64 KB tool result does
   * not turn the graph into a payload store.
   */
  inputPreview?: string;
  outputPreview?: string;
  reasoningPreview?: string;
  /** Raw call arguments, kept only so `turnOutcome` can read paths/commands. */
  args?: JsonValue;
  /**
   * The plan item this step was working to, from the newest successful
   * `todo_write` before the step started. It is a label, not a claim that the
   * item succeeded: the step state still comes from step/end.
   */
  planItem?: string;
  /** The log type that created this node, shown in the inspector. */
  eventType: string;
  children: ExecutionNode[];
}

export interface ExecutionTurn {
  number: number;
  state: ExecutionState;
  startSeq: number;
  endSeq?: number;
  reason?: string;
  nodes: ExecutionNode[];
}

export interface ExecutionGraph {
  turns: ExecutionTurn[];
  totalEvents: number;
  /** Types this build does not understand. They are counted, never guessed at. */
  unknownEvents: number;
  firstSeq: number;
  lastSeq: number;
}

/** What a turn actually left behind, derived only from recorded tool calls. */
export interface ExecutionOutcome {
  changedFiles: string[];
  commands: string[];
  checks: string[];
  artifacts: string[];
}

export const EMPTY_EXECUTION_OUTCOME: ExecutionOutcome = Object.freeze({
  changedFiles: [] as string[],
  commands: [] as string[],
  checks: [] as string[],
  artifacts: [] as string[],
});

export const EMPTY_EXECUTION_GRAPH: ExecutionGraph = Object.freeze({
  turns: [] as ExecutionTurn[],
  totalEvents: 0,
  unknownEvents: 0,
  firstSeq: 0,
  lastSeq: 0,
});

interface LlmSlot {
  node: ExecutionNode;
}

/** A text preview that keeps the log's whitespace out of a one-line card. */
export function preview(value: unknown, limit = 180): string {
  if (typeof value !== 'string') {
    if (value === null || value === undefined) return '';
    try {
      const encoded = JSON.stringify(value);
      return collapse(encoded, limit);
    } catch {
      return '';
    }
  }
  return collapse(value, limit);
}

function collapse(value: string, limit: number): string {
  const oneLine = value.replace(/\s+/g, ' ').trim();
  return oneLine.length > limit ? `${oneLine.slice(0, Math.max(0, limit - 1))}…` : oneLine;
}

function stateFromReason(reason: string | undefined): ExecutionState {
  switch ((reason ?? '').toLowerCase()) {
    case 'error':
      return 'error';
    case 'cancelled':
    case 'interrupted':
      return 'cancelled';
    default:
      return 'ok';
  }
}

function durationOf(meta: Record<string, unknown> | undefined): number | undefined {
  const raw = meta?.['durationMs'];
  return typeof raw === 'number' && Number.isFinite(raw) && raw >= 0 ? raw : undefined;
}

function numberMember(value: unknown): number | undefined {
  return typeof value === 'number' && Number.isFinite(value) ? value : undefined;
}

/**
 * The model name without the provider prefix.
 *
 * The graph keeps the full id on `node.model` for the inspector; the row label
 * only needs the part a reader compares at a glance. A model id without a
 * provider (`m`) is returned unchanged.
 */
function displayModel(model: string): string {
  const slash = model.lastIndexOf('/');
  const tail = slash >= 0 ? model.slice(slash + 1).trim() : model;
  return tail === '' ? model : tail;
}

/**
 * Label each step with the plan item that was current when it started.
 *
 * `todo_write` is a full replacement, so the last successful call before a
 * step is the plan in force for that step. A failed call is skipped: its
 * arguments are the request that was rejected, not the accepted plan. Only an
 * in-progress item, or the first pending one before work starts, is used; a
 * completed item would describe the step that already ended.
 */
function annotateStepPlans(turns: readonly ExecutionTurn[]): void {
  const updates: { seq: number; items: readonly PlanItem[] }[] = [];
  const collect = (nodes: readonly ExecutionNode[]): void => {
    for (const node of nodes) {
      if (node.kind === 'tool' && node.tool === 'todo_write' && node.state === 'ok' && node.args !== undefined) {
        const items = planFromArgs(node.args);
        if (items.length > 0) updates.push({ seq: node.seq, items });
      }
      collect(node.children);
    }
  };
  for (const turn of turns) collect(turn.nodes);
  updates.sort((a, b) => a.seq - b.seq);

  for (const turn of turns) {
    for (const step of turn.nodes) {
      if (step.kind !== 'step') continue;
      let current: readonly PlanItem[] | undefined;
      for (const update of updates) {
        if (update.seq >= step.seq) break;
        current = update.items;
      }
      const focus =
        current?.find((item) => item.status === 'in_progress') ??
        current?.find((item) => item.status === 'pending');
      if (focus !== undefined) step.planItem = collapse(focus.text, 80);
    }
  }
}

class GraphBuilder {
  private readonly turns: ExecutionTurn[] = [];
  private turn: ExecutionTurn | null = null;
  private step: ExecutionNode | null = null;
  private readonly steps = new Map<string, ExecutionNode>();
  private readonly tools = new Map<string, ExecutionNode>();
  private readonly approvals = new Map<string, ExecutionNode>();
  private readonly llms = new Map<string, LlmSlot>();
  private readonly seenSeq = new Set<number>();
  private unknown = 0;
  private total = 0;
  private first = 0;
  private last = 0;
  private nextId = 0;

  push(event: Event): void {
    // A replay may hand the same page twice; a node must not double-count it.
    if (this.seenSeq.has(event.seq)) return;
    this.seenSeq.add(event.seq);
    this.total += 1;
    if (this.first === 0 || event.seq < this.first) this.first = event.seq;
    if (event.seq > this.last) this.last = event.seq;

    if (!isKnownEventType(event.type)) {
      // A protocol row the chat surface does not model yet is data, not drift:
      // `request/header` and `session/system` appear in every real log. Only a
      // type outside EventType::ALL is worth warning the reader about.
      if (!PROTOCOL_EVENT_TYPES.has(event.type)) this.unknown += 1;
      return;
    }

    switch (event.type) {
      case 'turn/start':
        this.onTurnStart(event);
        break;
      case 'turn/end':
        this.onTurnEnd(event);
        break;
      case 'step/start':
        this.onStepStart(event);
        break;
      case 'step/end':
        this.onStepEnd(event);
        break;
      case 'user/message':
        this.onUserMessage(event);
        break;
      case 'llm/call':
        this.onLlmCall(event);
        break;
      case 'assistant/message':
        this.onAssistantMessage(event);
        break;
      case 'tool/call':
        this.onToolCall(event);
        break;
      case 'tool/result':
        this.onToolResult(event);
        break;
      case 'approval/request':
        this.onApprovalRequest(event);
        break;
      case 'approval/decision':
        this.onApprovalDecision(event);
        break;
      case 'subagent/catalog':
        this.onSubagentCatalog(event);
        break;
      case 'error':
        this.onError(event);
        break;
      default:
        // Known but not part of the execution tree (session/start, compaction,
        // terminal, ...). It is data, not an unknown type; the transcript owns it.
        break;
    }
  }

  finish(): ExecutionGraph {
    // A hand-written or forked log may present turns out of order. Sorting here
    // keeps the lanes readable without pretending the log itself was sorted.
    const turns = [...this.turns].sort((a, b) => a.number - b.number);
    annotateStepPlans(turns);
    return {
      turns,
      totalEvents: this.total,
      unknownEvents: this.unknown,
      firstSeq: this.first,
      lastSeq: this.last,
    };
  }

  private onTurnStart(event: Event): void {
    const payload = payloadOf<TurnStartPayload>(event);
    const number = numberMember(payload.number) ?? event.turn ?? this.turns.length + 1;
    this.openTurn(number, event);
  }

  private onTurnEnd(event: Event): void {
    const payload = payloadOf<TurnEndPayload>(event);
    const turn = this.ensureTurn(event);
    turn.state = stateFromReason(payload.reason);
    turn.endSeq = event.seq;
    if (typeof payload.reason === 'string' && payload.reason !== '') turn.reason = payload.reason;
    this.step = null;
    this.turn = null;
  }

  private onStepStart(event: Event): void {
    const payload = payloadOf<StepStartPayload>(event);
    const turn = this.ensureTurn(event);
    // `payload.index` is the contract's 0-based step index. The envelope's
    // `step` is 1-based, so it is only a fallback for a log that starts in the
    // middle of a step and never carried the start row.
    const index = numberMember(payload.index) ?? (event.step !== undefined && event.step > 0 ? event.step - 1 : 0);
    const step = this.ensureStep(turn, index, event);
    step.state = 'running';
    step.seq = event.seq;
    if (typeof payload.model === 'string' && payload.model !== '') step.model = payload.model;
  }

  private onStepEnd(event: Event): void {
    const payload = payloadOf<StepEndPayload>(event);
    const turn = this.ensureTurn(event);
    const index = numberMember(payload.index) ?? this.stepIndex(event);
    const step = this.ensureStep(turn, index, event);
    const reason = payload.reason ?? '';
    step.state = reason === 'error' ? 'error' : reason === 'cancelled' ? 'cancelled' : 'ok';
    step.endSeq = event.seq;
  }

  private onUserMessage(event: Event): void {
    const payload = payloadOf<UserMessagePayload>(event);
    const turn = this.ensureTurn(event);
    const text = preview(payload.text ?? '', 240);
    const notes: string[] = [];
    if (payload.steering === true) notes.push('steering');
    if (payload.plan === true) notes.push('仅查看');
    if (Array.isArray(payload.attachments) && payload.attachments.length > 0) {
      notes.push(`${payload.attachments.length} 个附件`);
    }
    turn.nodes.push(
      this.make('input', event, text === '' ? '（空消息）' : text, {
        state: 'ok',
        step: 0,
        detail: notes.join(' · '),
      }),
    );
  }

  private onLlmCall(event: Event): void {
    const payload = payloadOf<LLMCallPayload>(event);
    const step = this.ensureStepForEvent(event);
    const model = typeof payload.model === 'string' ? payload.model : '';
    const tools = Array.isArray(payload.tools) ? payload.tools.length : 0;
    const messages = numberMember(payload.messages);
    const detail = [
      messages === undefined ? '' : `${messages} 条消息`,
      tools > 0 ? `${tools} 个工具` : '',
    ]
      .filter(Boolean)
      .join(' · ');
    const node = this.make('llm', event, model === '' ? '模型调用' : displayModel(model), {
      state: 'running',
      step: step.step,
      model,
      detail,
    });
    step.children.push(node);
    this.llms.set(`${this.turn?.number ?? event.turn ?? 1}:${step.step}`, { node });
  }

  private onAssistantMessage(event: Event): void {
    const payload = payloadOf<AssistantMessagePayload>(event);
    const step = this.ensureStepForEvent(event);
    const key = `${this.turn?.number ?? event.turn ?? 1}:${step.step}`;
    let node = this.llms.get(key)?.node;
    if (node === undefined || node.endSeq !== undefined) {
      node = this.make('message', event, '模型回复', {
        state: 'running',
        step: step.step,
      });
      step.children.push(node);
    }
    node.detail = preview(payload.text ?? '', 240);
    const reasoning = preview(payload.reasoning ?? '', 600);
    if (reasoning !== '') node.reasoningPreview = reasoning;
    const output = preview(payload.text ?? '', 1200);
    if (output !== '') node.outputPreview = output;
    node.state = payload.stopReason === 'error' ? 'error' : 'ok';
    node.endSeq = event.seq;
    if (typeof payload.durationMs === 'number') node.durationMs = payload.durationMs;
    const usage = payload.usage;
    if (usage !== undefined) {
      const input = numberMember(usage.inputTokens);
      const output = numberMember(usage.outputTokens);
      if (input !== undefined) node.inputTokens = input;
      if (output !== undefined) node.outputTokens = output;
    }
  }

  private onToolCall(event: Event): void {
    const payload = payloadOf<ToolCallPayload>(event);
    const step = this.ensureStepForEvent(event);
    const callId = typeof payload.callId === 'string' ? payload.callId : '';
    const tool = typeof payload.tool === 'string' ? payload.tool : '工具';
    const node = this.make('tool', event, tool, {
      state: 'running',
      step: step.step,
      tool,
      ...(callId === '' ? {} : { callId }),
      detail: preview(payload.args ?? '', 160),
    });
    const input = preview(payload.args ?? '', 600);
    if (input !== '') node.inputPreview = input;
    if (payload.args !== undefined) node.args = payload.args;
    step.children.push(node);
    if (callId !== '') this.tools.set(callId, node);
  }

  private onToolResult(event: Event): void {
    const payload = payloadOf<ToolResultPayload>(event);
    const step = this.ensureStepForEvent(event);
    const callId = typeof payload.callId === 'string' ? payload.callId : '';
    let node = callId === '' ? undefined : this.tools.get(callId);
    const orphan = node === undefined;
    if (node === undefined) {
      // A result without a call is an orphan, not a success. It still happened,
      // so it gets a node instead of being dropped from the picture.
      const tool = typeof payload.tool === 'string' ? payload.tool : '工具';
      node = this.make('tool', event, tool, {
        state: 'error',
        step: step.step,
        tool,
        ...(callId === '' ? {} : { callId }),
        detail: '没有对应的 tool/call',
      });
      step.children.push(node);
      if (callId !== '') this.tools.set(callId, node);
    }
    node.state = payload.ok === true ? 'ok' : 'error';
    node.endSeq = event.seq;
    const output = preview(payload.output ?? '', 200);
    const outputPreview = preview(payload.output ?? '', 1600);
    if (outputPreview !== '') node.outputPreview = outputPreview;
    const code = typeof payload.code === 'string' && payload.code !== '' ? ` · ${payload.code}` : '';
    if (output === '') {
      node.detail = orphan ? '没有对应的 tool/call' : `无输出${code}`;
    } else {
      node.detail = orphan ? `没有对应的 tool/call · ${output}${code}` : `${output}${code}`;
    }
    if (payload.truncated === true) node.detail = `${node.detail} · 已截断`;
    const duration = durationOf(payload.meta);
    if (duration !== undefined) node.durationMs = duration;
  }

  private onApprovalRequest(event: Event): void {
    const payload = payloadOf<ApprovalRequestPayload>(event);
    const step = this.ensureStepForEvent(event);
    const callId = typeof payload.callId === 'string' ? payload.callId : '';
    const approvalId = typeof payload.approvalId === 'string' ? payload.approvalId : '';
    const tool = typeof payload.tool === 'string' ? payload.tool : '';
    const question = payload.kind === 'question';
    const node = this.make('approval', event, question ? '等待回答' : tool === '' ? '审批' : tool, {
      state: 'waiting',
      step: step.step,
      ...(callId === '' ? {} : { callId }),
      ...(tool === '' ? {} : { tool }),
      detail: preview(payload.reason ?? '', 180),
    });
    const input = preview(payload.args ?? '', 600);
    if (input !== '') node.inputPreview = input;
    if (payload.args !== undefined) node.args = payload.args;
    const parent = callId === '' ? undefined : this.tools.get(callId);
    (parent === undefined ? step : parent).children.push(node);
    if (approvalId !== '') this.approvals.set(approvalId, node);
  }

  private onApprovalDecision(event: Event): void {
    const payload = payloadOf<ApprovalDecisionPayload>(event);
    const step = this.ensureStepForEvent(event);
    const approvalId = typeof payload.approvalId === 'string' ? payload.approvalId : '';
    const callId = typeof payload.callId === 'string' ? payload.callId : '';
    let node = approvalId === '' ? undefined : this.approvals.get(approvalId);
    if (node === undefined && callId !== '') {
      for (const candidate of this.approvals.values()) {
        if (candidate.callId === callId) {
          node = candidate;
          break;
        }
      }
    }
    if (node === undefined) {
      node = this.make('approval', event, '审批', {
        state: 'ok',
        step: step.step,
        ...(callId === '' ? {} : { callId }),
      });
      step.children.push(node);
    }
    node.state = payload.decision === 'deny' ? 'denied' : 'ok';
    node.endSeq = event.seq;
    const note = preview(payload.note ?? '', 180);
    if (note !== '') node.detail = note;
    const notePreview = preview(payload.note ?? '', 800);
    if (notePreview !== '') node.outputPreview = notePreview;
  }

  private onSubagentCatalog(event: Event): void {
    const payload = payloadOf<SubagentCatalogPayload>(event);
    const step = this.ensureStepForEvent(event);
    const childId = typeof payload.childId === 'string' ? payload.childId : '';
    if (childId === '') return;
    const label =
      (typeof payload.name === 'string' && payload.name !== '' ? payload.name : undefined) ??
      (typeof payload.label === 'string' && payload.label !== '' ? payload.label : undefined) ??
      childId;
    const node = this.make('subagent', event, label, {
      state: 'ok',
      step: step.step,
      childId,
      detail: typeof payload.mode === 'string' ? payload.mode : '',
    });
    // The catalog row is written when the child's tool result comes back. Hang
    // it under that call when we can find it, otherwise under the step.
    let parent: ExecutionNode | undefined;
    for (let i = step.children.length - 1; i >= 0; i -= 1) {
      const candidate = step.children[i];
      if (candidate !== undefined && candidate.kind === 'tool' && candidate.tool === 'subagent') {
        parent = candidate;
        break;
      }
    }
    (parent ?? step).children.push(node);
  }

  private onError(event: Event): void {
    const turn = this.ensureTurn(event);
    const raw = event.payload;
    const record =
      raw !== null && typeof raw === 'object' && !Array.isArray(raw)
        ? (raw as Record<string, unknown>)
        : {};
    const message = typeof record['message'] === 'string' ? record['message'] : '未知错误';
    const node = this.make('error', event, '执行失败', {
      state: 'error',
      step: this.step?.step ?? 0,
      detail: preview(message, 220),
    });
    const output = preview(message, 1200);
    if (output !== '') node.outputPreview = output;
    // A turn-level failure (a lease conflict, a provider that could not start)
    // has no step to belong to. Inventing one would make the summary claim a
    // step the log never wrote.
    if (this.step !== null) this.step.children.push(node);
    else turn.nodes.push(node);
  }

  private openTurn(number: number, event: Event): ExecutionTurn {
    let turn = this.turns.find((candidate) => candidate.number === number);
    if (turn === undefined) {
      turn = {
        number,
        state: 'running',
        startSeq: event.seq,
        nodes: [],
      };
      this.turns.push(turn);
    }
    this.turn = turn;
    this.step = null;
    return turn;
  }

  private ensureTurn(event: Event): ExecutionTurn {
    const number =
      event.turn !== undefined && event.turn > 0
        ? event.turn
        : (this.turn?.number ?? (this.turns.length === 0 ? 1 : this.turns.length + 1));
    if (this.turn?.number !== number) return this.openTurn(number, event);
    return this.turn;
  }

  /**
   * The step an event belongs to, as the graph's 0-based index.
   *
   * Ordered logs always know `this.step`; that wins whenever the envelope
   * agrees with either spelling (`step` or `step + 1`, because older writers
   * and hand-written fixtures differ). With no open step, the envelope's
   * 1-based number is the only clue, so it is shifted down.
   */
  private stepIndex(event: Event): number {
    const current = this.step;
    if (current !== null) {
      const envelope = event.step;
      if (envelope === undefined || envelope === current.step || envelope === current.step + 1) {
        return current.step;
      }
    }
    if (event.step !== undefined && event.step > 0) return event.step - 1;
    return current?.step ?? 0;
  }

  private ensureStepForEvent(event: Event): ExecutionNode {
    const turn = this.ensureTurn(event);
    const index = this.stepIndex(event);
    return this.ensureStep(turn, index, event);
  }

  private ensureStep(turn: ExecutionTurn, index: number, event: Event): ExecutionNode {
    const key = `${turn.number}:${index}`;
    let step = this.steps.get(key);
    if (step === undefined) {
      step = this.make('step', event, `${index + 1}`, {
        state: 'running',
        step: index,
      });
      turn.nodes.push(step);
      this.steps.set(key, step);
    }
    this.step = step;
    return step;
  }

  private make(
    kind: ExecutionKind,
    event: Event,
    label: string,
    extra: {
      state: ExecutionState;
      step: number;
      detail?: string;
      callId?: string;
      tool?: string;
      childId?: string;
      model?: string;
    },
  ): ExecutionNode {
    this.nextId += 1;
    return {
      id: `exec-${String(this.nextId)}`,
      kind,
      label,
      detail: extra.detail ?? '',
      state: extra.state,
      turn: this.turn?.number ?? (event.turn ?? 1),
      step: extra.step,
      seq: event.seq,
      eventType: event.type,
      children: [],
      ...(extra.callId === undefined ? {} : { callId: extra.callId }),
      ...(extra.tool === undefined ? {} : { tool: extra.tool }),
      ...(extra.childId === undefined ? {} : { childId: extra.childId }),
      ...(extra.model === undefined ? {} : { model: extra.model }),
    };
  }
}

/**
 * Fold a log (or a page of one) into execution lanes.
 *
 * The input is sorted by `seq` defensively; duplicate seq values are counted
 * once. Unknown types are counted but never interpreted. Nothing throws: a
 * partial log is a partial picture, not a broken screen.
 */
export function buildExecutionGraph(events: readonly Event[]): ExecutionGraph {
  if (events.length === 0) return EMPTY_EXECUTION_GRAPH;
  let ordered: readonly Event[] = events;
  for (let i = 1; i < events.length; i += 1) {
    const previous = events[i - 1];
    const current = events[i];
    if (previous !== undefined && current !== undefined && current.seq < previous.seq) {
      ordered = [...events].sort((a, b) => a.seq - b.seq);
      break;
    }
  }
  const builder = new GraphBuilder();
  for (const event of ordered) builder.push(event);
  return builder.finish();
}

/** Count the nodes of one state, including the ones under tools and approvals. */
export function countState(graph: ExecutionGraph, state: ExecutionState): number {
  let count = 0;
  const walk = (nodes: readonly ExecutionNode[]): void => {
    for (const node of nodes) {
      if (node.state === state) count += 1;
      walk(node.children);
    }
  };
  for (const turn of graph.turns) walk(turn.nodes);
  return count;
}

/** Every tool node, used by the summary strip. */
export function countKind(graph: ExecutionGraph, kind: ExecutionKind): number {
  let count = 0;
  const walk = (nodes: readonly ExecutionNode[]): void => {
    for (const node of nodes) {
      if (node.kind === kind) count += 1;
      walk(node.children);
    }
  };
  for (const turn of graph.turns) walk(turn.nodes);
  return count;
}

const FILE_TOOLS = new Set([
  'fs.write',
  'fs.write_file',
  'fs.edit',
  'fs_edit',
  'fs.apply_patch',
  'fs_apply_patch',
  'write',
  'edit',
  'apply_patch',
]);
const SHELL_TOOLS = new Set(['shell', 'terminal', 'bash', 'exec', 'run_command']);
const ARTIFACT_TOOLS = new Set(['present', 'present_files', 'deliver', 'publish']);
const PATH_KEYS = new Set(['path', 'file', 'filename', 'files', 'paths', 'target']);
const COMMAND_KEYS = new Set(['command', 'cmd', 'script']);
const CHECK_PATTERN = /\b(test|tests|check|lint|typecheck|tsc|build|verify|audit|pytest|vitest|cargo)\b/i;
const PATCH_PATH = /(?:\*\*\* (?:Update|Add|Delete) File:|\+\+\+ b\/|--- a\/)\s*([^\n\r]+)/g;

function addUnique(target: Set<string>, value: string): void {
  const trimmed = value.trim();
  if (trimmed !== '') target.add(trimmed);
}

function collectValues(value: unknown, keys: ReadonlySet<string>, out: Set<string>, depth = 0): void {
  if (depth > 4 || value === null || value === undefined) return;
  if (Array.isArray(value)) {
    for (const item of value) collectValues(item, keys, out, depth + 1);
    return;
  }
  if (typeof value !== 'object') return;
  for (const [key, item] of Object.entries(value as Record<string, unknown>)) {
    if (keys.has(key) && typeof item === 'string') addUnique(out, item);
    collectValues(item, keys, out, depth + 1);
  }
}

function firstValue(value: unknown, keys: ReadonlySet<string>, depth = 0): string | undefined {
  if (depth > 4 || value === null || value === undefined) return undefined;
  if (Array.isArray(value)) {
    for (const item of value) {
      const found = firstValue(item, keys, depth + 1);
      if (found !== undefined) return found;
    }
    return undefined;
  }
  if (typeof value !== 'object') return undefined;
  for (const [key, item] of Object.entries(value as Record<string, unknown>)) {
    if (keys.has(key) && typeof item === 'string' && item.trim() !== '') return item.trim();
    const found = firstValue(item, keys, depth + 1);
    if (found !== undefined) return found;
  }
  return undefined;
}

function collectPatchPaths(value: unknown, out: Set<string>, depth = 0): void {
  if (depth > 4 || value === null || value === undefined) return;
  if (typeof value === 'string') {
    for (const match of value.matchAll(PATCH_PATH)) {
      const path = match[1];
      if (path !== undefined) addUnique(out, path);
    }
    return;
  }
  if (Array.isArray(value)) {
    for (const item of value) collectPatchPaths(item, out, depth + 1);
    return;
  }
  if (typeof value !== 'object') return;
  for (const item of Object.values(value as Record<string, unknown>)) {
    collectPatchPaths(item, out, depth + 1);
  }
}

/**
 * Read a turn's concrete output from its tool calls.
 *
 * This is a deliberately conservative projection: only paths and commands the
 * log actually recorded are shown. A failed call is still listed under checks or
 * commands, so "what was attempted" remains visible, but it never invents a file
 * change from a missing result.
 */
export function turnOutcome(turn: ExecutionTurn): ExecutionOutcome {
  const changed = new Set<string>();
  const commands = new Set<string>();
  const checks = new Set<string>();
  const artifacts = new Set<string>();

  const walk = (nodes: readonly ExecutionNode[]): void => {
    for (const node of nodes) {
      if (node.kind === 'tool') {
        const tool = (node.tool ?? node.label).toLowerCase();
        if (FILE_TOOLS.has(tool)) {
          collectValues(node.args, PATH_KEYS, changed);
          collectPatchPaths(node.args, changed);
        }
        if (SHELL_TOOLS.has(tool)) {
          const command = firstValue(node.args, COMMAND_KEYS);
          if (command !== undefined) {
            addUnique(CHECK_PATTERN.test(command) ? checks : commands, preview(command, 220));
          }
        }
        if (ARTIFACT_TOOLS.has(tool)) {
          collectValues(node.args, PATH_KEYS, artifacts);
        }
      }
      walk(node.children);
    }
  };
  walk(turn.nodes);

  const cap = (values: Set<string>, limit = 8): string[] => [...values].slice(0, limit);
  return {
    changedFiles: cap(changed),
    commands: cap(commands, 6),
    checks: cap(checks, 6),
    artifacts: cap(artifacts, 6),
  };
}
