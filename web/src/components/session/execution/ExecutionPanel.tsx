import { useMemo, useState } from 'react';
import { t as ui } from '../../../i18n';
import {
  countKind,
  countState,
  type ExecutionGraph,
  type ExecutionKind,
  type ExecutionNode,
  type ExecutionState,
  type ExecutionTurn,
} from '../../../state/execution/graph';
import '../../../styles/shell/execution.css';

export interface ExecutionPanelProps {
  graph: ExecutionGraph;
  /** The session is still producing events; the last lane can grow. */
  live: boolean;
  /** Older events exist on the server and are not in this graph yet. */
  partial?: boolean;
  /** Open a child session in the existing subagent window. */
  onOpenSubagent?: (childId: string) => void;
  /** Reveal this node's log position in the transcript. Omitted without a chat view. */
  onJumpToNode?: (node: ExecutionNode) => void;
}

const KIND_LABEL: Record<ExecutionKind, string> = {
  input: 'execution.kind.input',
  step: 'execution.kind.step',
  llm: 'execution.kind.llm',
  tool: 'execution.kind.tool',
  approval: 'execution.kind.approval',
  subagent: 'execution.kind.subagent',
  message: 'execution.kind.message',
  error: 'execution.kind.error',
};

const STATE_LABEL: Record<ExecutionState, string> = {
  running: 'execution.state.running',
  ok: 'execution.state.ok',
  error: 'execution.state.error',
  waiting: 'execution.state.waiting',
  denied: 'execution.state.denied',
  cancelled: 'execution.state.cancelled',
};

const KIND_GLYPH: Record<ExecutionKind, string> = {
  input: '↳',
  step: '▸',
  llm: '✦',
  tool: '⚒',
  approval: '?',
  subagent: '⌁',
  message: '✎',
  error: '!',
};

function stateWord(state: ExecutionState): string {
  return ui(STATE_LABEL[state]);
}

function kindWord(kind: ExecutionKind): string {
  return ui(KIND_LABEL[kind]);
}

function hasProblem(node: ExecutionNode): boolean {
  if (node.state === 'error' || node.state === 'denied' || node.state === 'waiting') return true;
  return node.children.some(hasProblem);
}

function turnHasProblem(turn: ExecutionTurn): boolean {
  if (turn.state === 'error' || turn.state === 'cancelled') return true;
  return turn.nodes.some(hasProblem);
}

function countNodes(nodes: readonly ExecutionNode[], kind: ExecutionKind): number {
  let count = 0;
  const walk = (list: readonly ExecutionNode[]): void => {
    for (const node of list) {
      if (node.kind === kind) count += 1;
      walk(node.children);
    }
  };
  walk(nodes);
  return count;
}

function duration(value: number | undefined): string {
  if (value === undefined) return '';
  if (value < 1000) return `${String(Math.round(value))}ms`;
  return `${(value / 1000).toFixed(value < 10_000 ? 1 : 0)}s`;
}

function NodeCard(props: {
  node: ExecutionNode;
  collapsed: ReadonlySet<string>;
  onToggle(id: string): void;
  onSelect(node: ExecutionNode): void;
  selected: string | null;
}): React.JSX.Element {
  const { node, collapsed, onToggle, onSelect, selected } = props;
  const hasChildren = node.children.length > 0;
  const isCollapsed = collapsed.has(node.id);
  return (
    <div className={`exec-node exec-node-${node.kind}`} data-kind={node.kind} data-state={node.state}>
      <div className="exec-node-row">
        {hasChildren ? (
          <button
            type="button"
            className="exec-node-toggle"
            aria-expanded={!isCollapsed}
            aria-label={isCollapsed ? ui('execution.expand') : ui('execution.collapse')}
            onClick={() => onToggle(node.id)}
          >
            {isCollapsed ? '▸' : '▾'}
          </button>
        ) : (
          <span className="exec-node-toggle-spacer" aria-hidden="true" />
        )}
        <button
          type="button"
          className={`exec-node-card${selected === node.id ? ' exec-node-card-selected' : ''}`}
          onClick={() => onSelect(node)}
          aria-pressed={selected === node.id}
        >
          <span className={`exec-node-glyph exec-glyph-${node.kind}`} aria-hidden="true">
            {KIND_GLYPH[node.kind]}
          </span>
          <span className="exec-node-copy">
            <span className="exec-node-title">
              <span className="exec-node-kind">{kindWord(node.kind)}</span>
              <span className="exec-node-label">{node.label}</span>
            </span>
            {node.detail !== '' && <span className="exec-node-detail">{node.detail}</span>}
          </span>
          <span className="exec-node-side">
            <span className={`exec-state exec-state-${node.state}`}>{stateWord(node.state)}</span>
            {duration(node.durationMs) !== '' && (
              <span className="exec-node-duration">{duration(node.durationMs)}</span>
            )}
            <span className="exec-node-seq">#{node.seq}</span>
          </span>
        </button>
      </div>
      {hasChildren && !isCollapsed && (
        <div className="exec-node-children">
          {node.children.map((child) => (
            <NodeCard
              key={child.id}
              node={child}
              collapsed={collapsed}
              onToggle={onToggle}
              onSelect={onSelect}
              selected={selected}
            />
          ))}
        </div>
      )}
    </div>
  );
}

export function ExecutionPanel(props: ExecutionPanelProps): React.JSX.Element {
  const { graph, live, partial = false, onOpenSubagent, onJumpToNode } = props;
  const [collapsedTurns, setCollapsedTurns] = useState<ReadonlySet<number>>(() => new Set());
  const [collapsedNodes, setCollapsedNodes] = useState<ReadonlySet<string>>(() => new Set());
  const [problemOnly, setProblemOnly] = useState(false);
  const [focusTurn, setFocusTurn] = useState<number | null>(null);
  const [selected, setSelected] = useState<ExecutionNode | null>(null);

  const visibleTurns = useMemo(() => {
    let turns = graph.turns;
    if (focusTurn !== null) turns = turns.filter((turn) => turn.number === focusTurn);
    if (problemOnly) turns = turns.filter(turnHasProblem);
    return turns;
  }, [graph.turns, focusTurn, problemOnly]);

  const tools = countKind(graph, 'tool');
  const approvals = countKind(graph, 'approval');
  const subagents = countKind(graph, 'subagent');
  const errors = countState(graph, 'error') + countState(graph, 'denied');

  const toggleTurn = (number: number): void => {
    setCollapsedTurns((current) => {
      const next = new Set(current);
      if (next.has(number)) next.delete(number);
      else next.add(number);
      return next;
    });
  };

  const toggleNode = (id: string): void => {
    setCollapsedNodes((current) => {
      const next = new Set(current);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const expandAll = (): void => {
    setCollapsedTurns(new Set());
    setCollapsedNodes(new Set());
  };

  const collapseAll = (): void => {
    setCollapsedTurns(new Set(graph.turns.map((turn) => turn.number)));
    setCollapsedNodes(new Set());
  };

  const empty = graph.turns.length === 0;

  return (
    <section className="exec-panel" aria-label={ui('execution.title')} data-testid="execution-panel">
      <header className="exec-head">
        <div className="exec-head-copy">
          <span className="exec-kicker">{ui('execution.kicker')}</span>
          <h2 className="exec-title">{ui('execution.title')}</h2>
        </div>
        <span className={`exec-live${live ? ' exec-live-on' : ''}`}>
          <span className="exec-live-dot" aria-hidden="true" />
          {live ? ui('execution.live') : ui('execution.settled')}
        </span>
      </header>

      <div className="exec-summary" data-testid="execution-summary">
        <span>
          <b>{String(graph.turns.length)}</b> {ui('execution.unit.turns')}
        </span>
        <span>
          <b>{String(countKind(graph, 'step'))}</b> {ui('execution.unit.steps')}
        </span>
        <span>
          <b>{String(tools)}</b> {ui('execution.unit.tools')}
        </span>
        <span>
          <b>{String(approvals)}</b> {ui('execution.unit.approvals')}
        </span>
        {subagents > 0 && (
          <span>
            <b>{String(subagents)}</b> {ui('execution.unit.subagents')}
          </span>
        )}
        {errors > 0 && (
          <span className="exec-summary-bad">
            <b>{String(errors)}</b> {ui('execution.unit.problems')}
          </span>
        )}
      </div>

      {graph.unknownEvents > 0 && (
        <p className="exec-note">{ui('execution.unknown', { v1: String(graph.unknownEvents) })}</p>
      )}
      {partial && <p className="exec-note">{ui('execution.partial')}</p>}

      <div className="exec-toolbar" role="toolbar" aria-label={ui('execution.toolbar')}>
        <label className="exec-select-wrap">
          <span className="exec-select-label">{ui('execution.replay')}</span>
          <select
            className="exec-select"
            aria-label={ui('execution.replay')}
            value={focusTurn === null ? '' : String(focusTurn)}
            onChange={(event) => {
              const value = event.target.value;
              setFocusTurn(value === '' ? null : Number(value));
            }}
          >
            <option value="">{ui('execution.allTurns')}</option>
            {graph.turns.map((turn) => (
              <option key={turn.number} value={String(turn.number)}>
                {ui('execution.turn', { v1: String(turn.number) })}
              </option>
            ))}
          </select>
        </label>
        <button type="button" className="exec-button" onClick={expandAll}>
          {ui('execution.expandAll')}
        </button>
        <button type="button" className="exec-button" onClick={collapseAll}>
          {ui('execution.collapseAll')}
        </button>
        <button
          type="button"
          className={`exec-button${problemOnly ? ' exec-button-on' : ''}`}
          aria-pressed={problemOnly}
          onClick={() => setProblemOnly((current) => !current)}
        >
          {ui('execution.onlyProblems')}
        </button>
      </div>

      {selected !== null && (
        <aside className="exec-inspect" data-testid="execution-inspect">
          <div className="exec-inspect-head">
            <span className="exec-inspect-kind">{kindWord(selected.kind)}</span>
            <strong className="exec-inspect-title">{selected.label}</strong>
            <button
              type="button"
              className="exec-inspect-close"
              aria-label={ui('execution.close')}
              onClick={() => setSelected(null)}
            >
              ✕
            </button>
          </div>
          <p className="exec-inspect-detail">{selected.detail === '' ? ui('execution.noDetail') : selected.detail}</p>
          <dl className="exec-inspect-facts">
            <div>
              <dt>{ui('execution.fact.state')}</dt>
              <dd>{stateWord(selected.state)}</dd>
            </div>
            <div>
              <dt>{ui('execution.fact.seq')}</dt>
              <dd>#{selected.seq}{selected.endSeq === undefined ? '' : ` – #${String(selected.endSeq)}`}</dd>
            </div>
            <div>
              <dt>{ui('execution.fact.event')}</dt>
              <dd>{selected.eventType}</dd>
            </div>
            {selected.inputTokens !== undefined && (
              <div>
                <dt>{ui('execution.fact.tokens')}</dt>
                <dd>
                  {selected.inputTokens === undefined ? '?' : String(selected.inputTokens)} in ·{' '}
                  {selected.outputTokens === undefined ? '?' : String(selected.outputTokens)} out
                </dd>
              </div>
            )}
          </dl>
          {onJumpToNode !== undefined && (
            <button
              type="button"
              className="exec-button exec-jump"
              onClick={() => onJumpToNode(selected)}
            >
              {ui('execution.jumpToChat')}
            </button>
          )}
          {selected.kind === 'subagent' && selected.childId !== undefined && onOpenSubagent !== undefined && (
            <button
              type="button"
              className="exec-button exec-open-child"
              onClick={() => onOpenSubagent(selected.childId ?? '')}
            >
              {ui('execution.openChild')}
            </button>
          )}
        </aside>
      )}

      {empty ? (
        <div className="exec-empty" data-testid="execution-empty">
          <span className="exec-empty-glyph" aria-hidden="true">
            ⌁
          </span>
          <p className="exec-empty-title">{ui('execution.empty')}</p>
          <p className="exec-empty-hint">{ui('execution.emptyHint')}</p>
        </div>
      ) : visibleTurns.length === 0 ? (
        <div className="exec-empty" data-testid="execution-filtered">
          <p className="exec-empty-title">{ui('execution.filtered')}</p>
          <button type="button" className="exec-button" onClick={() => setProblemOnly(false)}>
            {ui('execution.showAll')}
          </button>
        </div>
      ) : (
        <div className="exec-lanes">
          {visibleTurns.map((turn) => {
            const collapsed = collapsedTurns.has(turn.number);
            const turnTools = countNodes(turn.nodes, 'tool');
            const turnSteps = countNodes(turn.nodes, 'step');
            return (
              <article
                key={turn.number}
                className="exec-turn"
                data-state={turn.state}
                data-testid={`execution-turn-${String(turn.number)}`}
              >
                <button
                  type="button"
                  className="exec-turn-head"
                  aria-expanded={!collapsed}
                  onClick={() => toggleTurn(turn.number)}
                >
                  <span className={`exec-turn-dot exec-state-${turn.state}`} aria-hidden="true" />
                  <span className="exec-turn-title">{ui('execution.turn', { v1: String(turn.number) })}</span>
                  <span className={`exec-state exec-state-${turn.state}`}>{stateWord(turn.state)}</span>
                  <span className="exec-turn-meta">
                    {ui('execution.turnMeta', {
                      v1: String(turnSteps),
                      v2: String(turnTools),
                    })}
                  </span>
                  <span className="exec-turn-chevron" aria-hidden="true">
                    {collapsed ? '▸' : '▾'}
                  </span>
                </button>
                {!collapsed && (
                  <div className="exec-turn-body">
                    {turn.nodes.length === 0 ? (
                      <p className="exec-turn-empty">{ui('execution.turnEmpty')}</p>
                    ) : (
                      turn.nodes.map((node) => (
                        <NodeCard
                          key={node.id}
                          node={node}
                          collapsed={collapsedNodes}
                          onToggle={toggleNode}
                          onSelect={setSelected}
                          selected={selected?.id ?? null}
                        />
                      ))
                    )}
                  </div>
                )}
              </article>
            );
          })}
        </div>
      )}
    </section>
  );
}
