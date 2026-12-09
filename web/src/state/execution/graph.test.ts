import { describe, expect, it } from 'vitest';
import type { Event } from '../../api/core/events';
import {
  buildExecutionGraph,
  countKind,
  countState,
  preview,
  turnOutcome,
  type ExecutionNode,
} from './graph';

function ev(
  seq: number,
  type: string,
  payload: unknown,
  turn = 1,
  step = 0,
): Event {
  return {
    v: 1,
    seq,
    id: `e${String(seq)}`,
    ts: 1_700_000_000_000 + seq,
    session: 's_test',
    turn,
    step,
    type,
    payload,
  } as Event;
}

function child(node: ExecutionNode | undefined, kind: string): ExecutionNode {
  const found = node?.children.find((candidate) => candidate.kind === kind);
  if (found === undefined) throw new Error(`no ${kind} under ${node?.kind ?? 'nothing'}`);
  return found;
}

function fullTurn(): Event[] {
  return [
    ev(1, 'turn/start', { number: 1 }, 1),
    ev(2, 'step/start', { index: 0, model: 'm' }, 1, 0),
    ev(3, 'llm/call', { model: 'm', messages: 3, tools: ['fs.read'] }, 1, 0),
    ev(4, 'assistant/message', { text: '先读一下', stopReason: 'tool_use', usage: { inputTokens: 10, outputTokens: 2 } }, 1, 0),
    ev(5, 'tool/call', { callId: 'c1', tool: 'fs.read', args: { path: 'a.txt' } }, 1, 0),
    ev(6, 'approval/request', { approvalId: 'a1', callId: 'c1', tool: 'fs.read', reason: '读文件' }, 1, 0),
    ev(7, 'approval/decision', { approvalId: 'a1', callId: 'c1', decision: 'allow' }, 1, 0),
    ev(8, 'tool/result', { callId: 'c1', tool: 'fs.read', ok: true, output: 'hello', meta: { durationMs: 12 } }, 1, 0),
    ev(9, 'step/end', { index: 0, reason: 'tool_use' }, 1, 0),
    ev(10, 'step/start', { index: 1 }, 1, 1),
    ev(11, 'llm/call', { model: 'm', messages: 5 }, 1, 1),
    ev(12, 'assistant/message', { text: '读完了', stopReason: 'end_turn', usage: { outputTokens: 4 } }, 1, 1),
    ev(13, 'step/end', { index: 1, reason: 'end_turn' }, 1, 1),
    ev(14, 'turn/end', { reason: 'completed', steps: 2 }, 1),
  ];
}

describe('buildExecutionGraph', () => {
  it('folds a turn into steps, calls, approvals and a final answer', () => {
    const graph = buildExecutionGraph(fullTurn());
    expect(graph.turns).toHaveLength(1);
    const turn = graph.turns[0]!;
    expect(turn.number).toBe(1);
    expect(turn.state).toBe('ok');
    expect(turn.startSeq).toBe(1);
    expect(turn.endSeq).toBe(14);

    const steps = turn.nodes.filter((node) => node.kind === 'step');
    expect(steps).toHaveLength(2);
    const first = steps[0]!;
    expect(first.state).toBe('ok');
    expect(first.seq).toBe(2);

    const llm = child(first, 'llm');
    expect(llm.state).toBe('ok');
    expect(llm.model).toBe('m');
    expect(llm.inputTokens).toBe(10);
    expect(llm.outputTokens).toBe(2);

    const tool = child(first, 'tool');
    expect(tool.callId).toBe('c1');
    expect(tool.state).toBe('ok');
    expect(tool.durationMs).toBe(12);

    const approval = child(tool, 'approval');
    expect(approval.state).toBe('ok');
    expect(approval.detail).toBe('读文件');

    const last = steps[1]!;
    expect(child(last, 'llm').state).toBe('ok');
  });

  it('keeps a tool with no result running instead of calling it a success', () => {
    const graph = buildExecutionGraph([
      ev(1, 'turn/start', { number: 1 }),
      ev(2, 'step/start', { index: 0 }),
      ev(3, 'tool/call', { callId: 'c1', tool: 'shell' }),
    ]);
    const tool = child(graph.turns[0]!.nodes[0]!, 'tool');
    expect(tool.state).toBe('running');
    expect(tool.detail).toBe('');
  });

  it('marks a denied approval and a failed tool', () => {
    const graph = buildExecutionGraph([
      ev(1, 'turn/start', { number: 1 }),
      ev(2, 'tool/call', { callId: 'c1', tool: 'fs.write' }),
      ev(3, 'approval/request', { approvalId: 'a1', callId: 'c1', tool: 'fs.write' }),
      ev(4, 'approval/decision', { approvalId: 'a1', callId: 'c1', decision: 'deny', note: '不要写' }),
      ev(5, 'tool/result', { callId: 'c1', tool: 'fs.write', ok: false, code: 'denied' }),
    ]);
    const step = graph.turns[0]!.nodes[0]!;
    const tool = child(step, 'tool');
    expect(tool.state).toBe('error');
    expect(tool.detail).toContain('denied');
    expect(child(tool, 'approval').state).toBe('denied');
    expect(child(tool, 'approval').detail).toBe('不要写');
  });

  it('gives an orphan result a node with an error, not a silent success', () => {
    const graph = buildExecutionGraph([
      ev(1, 'turn/start', { number: 1 }),
      ev(2, 'tool/result', { callId: 'ghost', tool: 'fs.read', ok: true, output: 'x' }),
    ]);
    const tool = child(graph.turns[0]!.nodes[0]!, 'tool');
    expect(tool.state).toBe('ok');
    expect(tool.detail).toContain('没有对应的 tool/call');
  });

  it('hangs a child catalog under the subagent tool that started it', () => {
    const graph = buildExecutionGraph([
      ev(1, 'turn/start', { number: 1 }),
      ev(2, 'tool/call', { callId: 'c2', tool: 'subagent' }),
      ev(3, 'tool/result', { callId: 'c2', tool: 'subagent', ok: true, output: 'ok' }),
      ev(4, 'subagent/catalog', { childId: 'child-1', name: 'agent 2', mode: 'one shot' }),
    ]);
    const tool = child(graph.turns[0]!.nodes[0]!, 'tool');
    const subagent = child(tool, 'subagent');
    expect(subagent.childId).toBe('child-1');
    expect(subagent.label).toBe('agent 2');
    expect(subagent.detail).toBe('one shot');
  });

  it('sorts a reordered log and counts duplicate seq once', () => {
    const events = [
      ev(5, 'turn/end', { reason: 'completed' }),
      ev(1, 'turn/start', { number: 1 }),
      ev(3, 'tool/call', { callId: 'c1', tool: 'fs.read' }),
      ev(4, 'tool/result', { callId: 'c1', tool: 'fs.read', ok: true }),
      ev(2, 'tool/call', { callId: 'c1', tool: 'fs.read' }),
      ev(2, 'tool/call', { callId: 'c1', tool: 'fs.read' }),
    ];
    const graph = buildExecutionGraph(events);
    expect(graph.totalEvents).toBe(5);
    expect(graph.turns[0]!.endSeq).toBe(5);
    expect(graph.turns[0]!.state).toBe('ok');
  });

  it('uses the real 1-based envelope step without inventing a fourth step', () => {
    const graph = buildExecutionGraph([
      ev(1, 'turn/start', { number: 1 }, 1),
      ev(2, 'step/start', { index: 0 }, 1, 1),
      ev(3, 'llm/call', { model: 'm', messages: 1 }, 1, 1),
      ev(4, 'tool/call', { callId: 'c1', tool: 'fs.read', args: {} }, 1, 1),
      ev(5, 'tool/result', { callId: 'c1', ok: true, output: 'ok' }, 1, 1),
      ev(6, 'step/end', { index: 0, reason: 'end_turn' }, 1, 1),
      ev(7, 'turn/end', { reason: 'completed' }, 1),
    ]);
    expect(graph.turns).toHaveLength(1);
    const steps = graph.turns[0]!.nodes.filter((node) => node.kind === 'step');
    expect(steps).toHaveLength(1);
    expect(steps[0]!.state).toBe('ok');
    expect(steps[0]!.children.map((node) => node.kind)).toEqual(['llm', 'tool']);
  });

  it('keeps a turn-level failure out of a step that never started', () => {
    const graph = buildExecutionGraph([
      ev(1, 'turn/start', { number: 1 }, 1),
      ev(2, 'error', { message: 'lease conflict', retryable: false }, 1),
      ev(3, 'turn/end', { reason: 'error', steps: 0 }, 1),
    ]);
    expect(graph.turns).toHaveLength(1);
    expect(graph.turns[0]!.nodes.filter((node) => node.kind === 'step')).toHaveLength(0);
    expect(graph.turns[0]!.nodes.filter((node) => node.kind === 'error')).toHaveLength(1);
    expect(countKind(graph, 'step')).toBe(0);
  });

  it('counts unknown types without inventing nodes', () => {
    const graph = buildExecutionGraph([
      ev(1, 'vendor/future-event', { marker: 'x' }),
      ev(2, 'turn/start', { number: 1 }),
    ]);
    expect(graph.unknownEvents).toBe(1);
    expect(graph.turns).toHaveLength(1);
    expect(graph.turns[0]!.nodes).toHaveLength(0);
  });

  it('does not call unmodelled protocol rows unknown', () => {
    const graph = buildExecutionGraph([
      ev(1, 'session/system', { system: 'x', systemBytes: 1, systemFingerprint: 'abc' }),
      ev(2, 'request/header', { reason: 'initial', model: 'm', messages: 1, tools: [] }),
      ev(3, 'request/context', { model: 'm', messages: 1, tools: 0, systemBytes: 1, systemFingerprint: 'abc' }),
      ev(4, 'turn/start', { number: 1 }),
    ]);
    expect(graph.unknownEvents).toBe(0);
    expect(graph.totalEvents).toBe(4);
    expect(graph.turns).toHaveLength(1);
  });

  it('counts states and kinds through the tree', () => {
    const graph = buildExecutionGraph(fullTurn());
    expect(countState(graph, 'ok')).toBeGreaterThan(4);
    expect(countKind(graph, 'tool')).toBe(1);
    expect(countKind(graph, 'approval')).toBe(1);
  });

  it('keeps a one-line, bounded preview', () => {
    expect(preview('a\n b\t c')).toBe('a b c');
    expect(preview('x'.repeat(300)).length).toBe(180);
    expect(preview({ a: 1 })).toBe('{"a":1}');
  });

  it('keeps inputs, reasoning and outputs as bounded previews', () => {
    const graph = buildExecutionGraph([
      ev(1, 'turn/start', { number: 1 }),
      ev(2, 'step/start', { index: 0 }),
      ev(3, 'llm/call', { model: 'm', messages: 2 }),
      ev(4, 'assistant/message', { text: '准备写文件', reasoning: '先确认路径再写入', stopReason: 'tool_use' }),
      ev(5, 'tool/call', { callId: 'c1', tool: 'fs.write', args: { path: 'notes/a.md', content: 'hello' } }),
      ev(6, 'tool/result', { callId: 'c1', tool: 'fs.write', ok: true, output: 'written' }),
      ev(7, 'step/end', { index: 0, reason: 'tool_use' }),
      ev(8, 'turn/end', { reason: 'completed' }),
    ]);
    const step = graph.turns[0]!.nodes[0]!;
    const llm = child(step, 'llm');
    expect(llm.reasoningPreview).toContain('先确认路径');
    expect(llm.outputPreview).toContain('准备写文件');
    const tool = child(step, 'tool');
    expect(tool.inputPreview).toContain('notes/a.md');
    expect(tool.outputPreview).toBe('written');
  });

  it('derives a turn outcome from paths and commands, not guesses', () => {
    const graph = buildExecutionGraph([
      ev(1, 'turn/start', { number: 1 }),
      ev(2, 'step/start', { index: 0 }),
      ev(3, 'tool/call', { callId: 'w1', tool: 'fs.write', args: { path: 'src/a.ts', content: 'x' } }),
      ev(4, 'tool/result', { callId: 'w1', tool: 'fs.write', ok: true, output: 'ok' }),
      ev(5, 'tool/call', { callId: 's1', tool: 'shell', args: { command: 'npm test' } }),
      ev(6, 'tool/result', { callId: 's1', tool: 'shell', ok: true, output: 'pass' }),
      ev(7, 'tool/call', { callId: 's2', tool: 'shell', args: { command: 'echo hello' } }),
      ev(8, 'tool/result', { callId: 's2', tool: 'shell', ok: true, output: 'hello' }),
      ev(9, 'tool/call', { callId: 'p1', tool: 'present', args: { path: 'out/report.pdf' } }),
      ev(10, 'tool/result', { callId: 'p1', tool: 'present', ok: true, output: 'presented' }),
      ev(11, 'turn/end', { reason: 'completed' }),
    ]);
    const outcome = turnOutcome(graph.turns[0]!);
    expect(outcome.changedFiles).toEqual(['src/a.ts']);
    expect(outcome.checks).toEqual(['npm test']);
    expect(outcome.commands).toEqual(['echo hello']);
    expect(outcome.artifacts).toEqual(['out/report.pdf']);
  });

  it('keeps the provider prefix in the inspector but shortens the row label', () => {
    const graph = buildExecutionGraph([
      ev(1, 'turn/start', { number: 1 }),
      ev(2, 'step/start', { index: 0 }),
      ev(3, 'llm/call', { model: 'vendor/model-1', messages: 2 }),
    ]);
    const llm = child(graph.turns[0]!.nodes[0]!, 'llm');
    expect(llm.model).toBe('vendor/model-1');
    expect(llm.label).toBe('model-1');
  });

  it('labels a step with the plan item in force when it started', () => {
    const graph = buildExecutionGraph([
      ev(1, 'turn/start', { number: 1 }),
      ev(2, 'step/start', { index: 0 }),
      ev(3, 'tool/call', {
        callId: 'todo-1',
        tool: 'todo_write',
        args: {
          items: [
            { text: '检查仓库结构', status: 'in_progress' },
            { text: '写验收报告', status: 'pending' },
          ],
        },
      }),
      ev(4, 'tool/result', { callId: 'todo-1', tool: 'todo_write', ok: true, output: 'updated' }),
      ev(5, 'step/end', { index: 0, reason: 'tool_use' }),
      ev(6, 'step/start', { index: 1 }),
      ev(7, 'llm/call', { model: 'm', messages: 2 }),
      ev(8, 'step/end', { index: 1, reason: 'end_turn' }),
      ev(9, 'turn/end', { reason: 'completed' }),
    ]);
    const steps = graph.turns[0]!.nodes.filter((node) => node.kind === 'step');
    expect(steps[0]!.planItem).toBeUndefined();
    expect(steps[1]!.planItem).toBe('检查仓库结构');
  });

  it('does not label a step from a rejected plan write', () => {
    const graph = buildExecutionGraph([
      ev(1, 'turn/start', { number: 1 }),
      ev(2, 'step/start', { index: 0 }),
      ev(3, 'tool/call', {
        callId: 'todo-1',
        tool: 'todo_write',
        args: { items: [{ text: '不该出现', status: 'in_progress' }] },
      }),
      ev(4, 'tool/result', { callId: 'todo-1', tool: 'todo_write', ok: false, output: 'rejected' }),
      ev(5, 'step/end', { index: 0, reason: 'tool_use' }),
      ev(6, 'step/start', { index: 1 }),
      ev(7, 'step/end', { index: 1, reason: 'end_turn' }),
      ev(8, 'turn/end', { reason: 'completed' }),
    ]);
    const steps = graph.turns[0]!.nodes.filter((node) => node.kind === 'step');
    expect(steps[1]!.planItem).toBeUndefined();
  });

  it('folds 500 events well under the MVP budget', () => {
    const events: Event[] = [];
    for (let i = 0; i < 250; i += 1) {
      const seq = i * 2 + 1;
      events.push(ev(seq, 'turn/start', { number: i + 1 }));
      events.push(ev(seq + 1, 'tool/call', { callId: `c${String(i)}`, tool: 'fs.read' }));
    }
    const started = performance.now();
    const graph = buildExecutionGraph(events);
    const elapsed = performance.now() - started;
    expect(graph.totalEvents).toBe(500);
    expect(graph.turns).toHaveLength(250);
    expect(elapsed).toBeLessThan(100);
  });
});
