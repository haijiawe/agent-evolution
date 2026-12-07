// 过程组：DSH 的 ChatGroupSeat/ChatNodeSeat 原件在这里被喂上 agent-evolution 的行投影。
//
// DSH 原本由 cordis 注入一组服务（会话快照 store、过程折叠引擎、插槽渲染器）。
// agent-evolution 没有那套快照引擎，所以这个文件只做三件事：
//   1. 把一轮里的工具/事件行包成 DSH 认识的 group（members + ProcessGroupData）；
//   2. 提供 ChatGroupSeat 需要的钩子（稳定的 no-op 或只读常量），让它的折叠判定全部走「不折外层」分支——
//      整回合折叠是 DSH 的另一个能力，agent-evolution 的档位在 rows.ts 里做，两层不要打架；
//   3. renderSlot('conversation.chat.node') 回落到本树的 TranscriptRow，叶子行的样子仍由我们决定。
//
// 头部的展开/收起是 ChatGroupSeat 自己的 useDisclosure。动效本由 flow-motion 驱动，
// 我们没有搬 motion 引擎，改用 chat.css 的一条替身规则（头 aria-expanded !== true 时藏 body）；
// 这一处差异写在 docs/16-chat-ui-port.md。
import { memo, useCallback, useMemo } from 'react';
import { ChatGroupSeat } from '../../vendor/chat/chat/ChatGroupSeat';
import { EMPTY_CHAT_SNAPSHOT } from '../../vendor/chat/contract/snapshot';
import { createSnapshotStore } from '../../vendor/chat/shims/store';
import type { ChatNode } from '../../vendor/chat/contract/chat-nodes';
import type { NodeReference } from '../../vendor/chat/contract/conversation';
import type { ProcessActivity, ProcessActivitySummary, ProcessGroupData } from '../../vendor/chat/contract/process-groups';
import type { ChatNodeStore } from '../../vendor/chat/contract/snapshot';
import type {
  ChatNodeOwnerProps,
  ChatActions,
  ChatFlowSlotProps,
  RenderSlot,
  SessionSnapshot,
  UseChatGroup,
  UseChatNode,
  UseChatNodeBottom,
  UseChatNodeProcess,
  UseGroupHeaderAction,
  UseStore,
} from '../../vendor/chat/contract/slots';
import type { ChatStoreState } from '../../vendor/chat/contract/store';
import type { ProcessEntry } from '../../state/transcript/chatEntries';
import type { Row } from '../../state/transcript/rows';
import type { ProcessDetail } from '../../state/preferences/preferences';
import { TranscriptRow } from './TranscriptRow';
import { loadImage, renderFactorySlot, t, useGroupAction, usePresentation } from './chatSeats';

/** 工具名 → DSH 的过程分类。表在本地维护：名字由 agent-evolution 的工具注册表决定。 */
const TOOL_ACTIVITY: Record<string, ProcessActivity> = {
  read: 'read', read_file: 'read', fs_read: 'read', session_trace: 'read', repo_map: 'read',
  read_image: 'readImage',
  glob: 'search', grep: 'search', fs_glob: 'search', fs_grep: 'search', search_context: 'search',
  write: 'write', write_file: 'write', fs_write: 'write',
  edit: 'edit', edit_file: 'edit', fs_edit: 'edit', fs_apply_patch: 'edit', checkpoint: 'edit',
  worktree: 'edit',
  bash: 'commands', shell: 'commands', exec: 'commands', job: 'commands', pty: 'commands',
  verify: 'commands',
  environment: 'read',
  lsp: 'code',
  web_search: 'webSearch', browser_session: 'webSearch',
  fetch: 'webFetch', web_fetch: 'webFetch', browser_check: 'webFetch',
  subagent: 'subagents', subagent_task: 'subagents',
  todo_write: 'plan', plan: 'plan',
  present: 'questions', question: 'questions',
  skill: 'tools', task: 'tools',
};

const ACTIVITY_ORDER: readonly ProcessActivity[] = [
  'read', 'readImage', 'search', 'write', 'edit', 'commands', 'code',
  'webSearch', 'webFetch', 'subagents', 'plan', 'questions', 'tools', 'context',
];

function activityOf(row: Row): ProcessActivity {
  if (row.kind === 'tool') return TOOL_ACTIVITY[row.tool] ?? 'tools';
  return 'tools';
}

function summaryOf(entry: ProcessEntry): ProcessActivitySummary {
  const counts = new Map<ProcessActivity, number>();
  for (const row of entry.rows) {
    const kind = activityOf(row);
    counts.set(kind, (counts.get(kind) ?? 0) + 1);
  }
  const ranked = [...counts.entries()]
    .sort((a, b) => b[1] - a[1] || ACTIVITY_ORDER.indexOf(a[0]) - ACTIVITY_ORDER.indexOf(b[0]))
    .map(([kind, count]) => ({ kind, count }));
  // 跑着的时候头显示「正在做…」。最后一个还没回来的工具就是那件事；没有就说在调用工具。
  const runningRow = entry.running
    ? [...entry.rows].reverse().find((row) => row.kind === 'tool' && !row.done)
    : undefined;
  const runningKind = runningRow === undefined ? 'tools' : activityOf(runningRow);
  const running = entry.running && runningKind !== 'context'
    ? runningKind as ProcessActivitySummary['running']
    : undefined;
  return { counts: ranked, running, runningDetail: '' };
}

// ── 钩子替身：身份稳定，memo 才不会被每渲染新建的函数打穿 ────────────────

const EMPTY_STORE: ChatStoreState = { turnProcesses: [] };

const USE_STORE: UseStore = (selector) => selector(EMPTY_STORE);

const ACTIONS: ChatActions = { setTurnProcessOpen: () => {} };

/**
 * 整回合折叠是 DSH 的另一个能力；agent-evolution 的档位在行投影层做，这里永远没有结论。
 * 但 SessionSnapshot 的字段是必需的——少一个就会让「重试/继续加载」分支走错，
 * 所以这里必须把「没有历史、没有待提交、没有打开错误」逐条写出来，而不是只写 running。
 */
const IDLE_SESSION: SessionSnapshot = {
  running: false,
  openState: 'open',
  openError: null,
  hasMore: false,
  loadingOlder: false,
  historyLoadStatus: 'complete',
  historyWasPartial: false,
  pendingSubmissions: [],
};
const USE_SESSION: ChatFlowSlotProps['useSession'] = (selector) => selector(IDLE_SESSION);
const USE_CHAT: ChatFlowSlotProps['useChat'] = (selector) => selector(EMPTY_CHAT_SNAPSHOT);
const USE_CONNECTION_STATE: ChatFlowSlotProps['useConnectionState'] = (selector) => selector('connected');
const USE_CHAT_NODE_PROCESS: UseChatNodeProcess = () => undefined;
const USE_CHAT_NODE_BOTTOM: UseChatNodeBottom = () => false;

const USE_GROUP_HEADER_ACTION: UseGroupHeaderAction = () => {};

// ChatNodeSeat 要一个 store 句柄来重绑 keyed 钩子；我们不接快照引擎，给一个空桩。
const NODE_STORE = createSnapshotStore(0) as unknown as ChatNodeStore;

export interface ChatProcessGroupProps {
  entry: ProcessEntry;
  detail: ProcessDetail;
}

export const ChatProcessGroup = memo(function ChatProcessGroup({ entry, detail }: ChatProcessGroupProps) {
  const group: ProcessGroupData = useMemo(
    // turn 为 null 只出现在日志还没有 turn/start 的极早期；DSH 要一个数字，给 0 表示「未编号」。
    () => ({ turn: entry.turn ?? 0, closed: !entry.running, summary: summaryOf(entry) }),
    [entry],
  );
  const members = useMemo<NodeReference[]>(() => entry.rows.map((row) => ({ kind: 'node', key: row.key })), [entry]);
  const nodes = useMemo(() => {
    const map = new Map<string, ChatNode>();
    for (const row of entry.rows) {
      // 节点的 kind/data 不进渲染：renderSlot 直接用 node.key 取回这一行。
      // 给 DSH 一个真实存在的 kind，是为了让它的 isAtOrOutside/turnProcess 判定有输入可读。
      map.set(row.key, {
        key: row.key,
        kind: 'tool',
        data: { root: { callId: '', name: '', state: 'settled' } },
        target: 'chat',
        anchorSeq: row.seq,
        visibility: 'visible',
        location: { kind: 'session' },
      } as unknown as ChatNode);
    }
    return map;
  }, [entry]);

  const useChatGroupForKey: UseChatGroup = useCallback((key, selector) => (
    selector(key === entry.key ? { members, data: group } : undefined)
  ), [entry.key, members, group]);

  const useChatNodeOf: UseChatNode = useCallback(((key: string, selector?: (node: ChatNode | undefined) => unknown) => {
    const node = nodes.get(key);
    return selector === undefined ? node : selector(node);
  }) as UseChatNode, [nodes]);

  const rowsByKey = useMemo(() => new Map(entry.rows.map((row) => [row.key, row])), [entry]);

  const renderNode: RenderSlot = useCallback(((key: string, props: unknown) => {
    if (key !== 'conversation.chat.node') return null;
    const node = (props as { node?: ChatNode }).node;
    const row = node === undefined ? undefined : rowsByKey.get(node.key);
    return row === undefined ? null : <TranscriptRow row={row} detail={detail} />;
  }) as RenderSlot, [rowsByKey, detail]);

  // useChatGroup 由 ChatGroupSeat 的调用点单独传（它不在 SeatProps 里），所以这里排掉。
  const seatProps: Omit<ChatFlowSlotProps, 'useChatGroup'> & ChatNodeOwnerProps & {
    nodeStore: ChatNodeStore;
    deferCollapse: boolean;
  } = {
    nodeStore: NODE_STORE,
    // 过程组这一层不画待提交输入与运行时钟：那是整屏流程（DSH 的 ChatFlow）的职责，
    // 这里给空事实，等流程层真搬进来时由它统一提供。
    entries: [],
    pendingInputs: [],
    useSession: USE_SESSION,
    useChat: USE_CHAT,
    useConnectionState: USE_CONNECTION_STATE,
    loadImage,
    // 过程组里的行不提供「打开文件 / 跳工具调用 / 分叉」三个入口：它们的宿主在
    // 会话视图那一层，等接线时再透传；这里给空实现，免得组件拿到 undefined。
    openFile: () => {},
    inspectCall: () => {},
    forkAt: () => {},
    renderFactorySlot,
    useChatNode: useChatNodeOf,
    useChatNodeProcess: USE_CHAT_NODE_PROCESS,
    useChatNodeBottom: USE_CHAT_NODE_BOTTOM,
    usePresentation,
    useStore: USE_STORE,
    actions: ACTIONS,
    useGroupAction,
    useGroupHeaderAction: USE_GROUP_HEADER_ACTION,
    renderSlot: renderNode,
    t,
    deferCollapse: false,
  };

  return <ChatGroupSeat {...seatProps} groupKey={entry.key} useChatGroup={useChatGroupForKey} />;
});
