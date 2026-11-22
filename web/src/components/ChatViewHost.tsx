// DSH ChatView 的宿主：把 hearth 的行投影喂给原件，替掉我们自己的虚拟化转录。
//
// 分工要说清楚：滚动、锚定、贴底、回合轨、运行时钟、待提交回声都由 DSH 的
// ChatView + use-chat-scroll + use-chat-viewport 负责（那是用户抱怨没生效的那层）；
// 每一行长什么样仍由我们的 ChatFlowEntry 决定（renderSlot 的回落）。
//
// 与 DSH 的差别，以及为什么：
//   1. 没有分页。DSH 靠 loadOlder/consumeOlder + 服务端一页页取；hearth 的日志
//      读取是全量的，所以 hasMore 恒 false、historyLoadStatus 恒 complete。
//      这不是省事，是我们确实没有更早的一页——长会话的成本因此是「全量渲染」。
//   2. 没有整回合折叠。档位已经在行投影层（chatEntries.ts）折过一次，这里再折
//      就是双折，所以 useChatNodeProcess 恒 undefined。
//   3. 没有本地回声。提交后等日志回来才出现消息，所以 pendingSubmissions 恒空。
import { useCallback, useLayoutEffect, useMemo, useRef, useSyncExternalStore } from 'react';
import type { ReactNode } from 'react';
import type { Row } from '../state/rows';
import type { ProcessDetail } from '../state/preferences';
import { PROCESS_DETAILS, preferencesStore } from '../state/preferences';
import { chatFlow } from '../state/chatEntries';
import { ChatSnapshotSource, chatSnapshotOf } from '../state/chatSnapshot';
import { ChatView } from '../vendor/chat/chat/ChatView';
import { ChatFlow } from '../vendor/chat/chat/ChatFlow';
import type {
  ChatFlowSlotProps,
  SessionSnapshot,
  UseConversation,
} from '../vendor/chat/contract/slots';
import type { ChatStoreState } from '../vendor/chat/contract/store';
import { ChatFlowEntry } from './ChatFlow';
import { emptyStateOf } from './Transcript';
import { loadImage, renderFactorySlot, t, useGroupAction, usePresentation } from './chatSeats';
import { Markdown } from './Markdown';
import '../styles/transcript.css';
import '../styles/chat.css';

const DETAIL_LABEL: Record<ProcessDetail, string> = {
  brief: '精简',
  standard: '标准',
  verbose: '详细',
};

const DETAIL_HINT: Record<ProcessDetail, string> = {
  brief: '只留对话正文，以及需要你动手的审批、错误与压缩提示',
  standard: '对话正文、工具卡与轮结束页脚；步骤与请求事件收起',
  verbose: '全部事件，包括步骤开始、模型调用与未知类型',
};

// 折叠状态：我们没有接整回合折叠，给一份恒空的 store 与恒真的 policy。
const STORE_STATE: ChatStoreState = { turnProcesses: [] };
const USE_STORE: ChatFlowSlotProps['useStore'] = (selector) => selector(STORE_STATE);
const ACTIONS: ChatFlowSlotProps['actions'] = { setTurnProcessOpen: () => {} };

// 阅读位置只活在内存里，按会话分开。DSH 存进会话设置，我们没有那份存储；
// 界面重启后回到「跟尾部」，这是诚实的默认值，不是丢数据。
const SCROLL_POSITIONS = new Map<string, { anchorKey: string; anchorTop: number; scrollTop: number }>();

export interface ChatViewHostProps {
  sessionId: string;
  rows: Row[];
  rowKeys: readonly string[];
  /** 空态时说的那句话；三种事实的判据在 Transcript.emptyStateOf。 */
  emptyHint?: string;
  /** 过程可见性档位；不传就跟随偏好。 */
  detail?: ProcessDetail;
  running: boolean;
  connecting: boolean;
  /** 会话工作区：原件用它把相对路径解析成绝对路径。 */
  cwd?: string;
}

export function ChatViewHost({
  sessionId, rows, rowKeys, emptyHint, detail, running, connecting, cwd,
}: ChatViewHostProps) {
  const store = preferencesStore();
  const preferred = useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot).process;
  const effective = detail ?? preferred;

  // rowKeys 是新鲜度信号（rows 身份不变、内容是 push 进去的），与 Transcript 同理。
  const flow = useMemo(() => chatFlow(rows, effective), [rows, rowKeys, effective]);
  const entries = flow.entries;
  // 三种空是三种事实（日志没事件 / 有事件没消息 / 档位藏了消息），容器换了
  // 判据也不能丢：合成一句「没有内容」会让人以为会话坏了。
  const empty = emptyStateOf(rows, entries.length);
  const bundle = useMemo(() => chatSnapshotOf(entries), [entries]);

  const sessionSnapshot = useMemo<SessionSnapshot>(() => ({
    running,
    openState: 'open',
    openError: null,
    hasMore: false,
    loadingOlder: false,
    historyLoadStatus: 'complete',
    historyWasPartial: false,
    pendingSubmissions: [],
  }), [running]);

  const sourceRef = useRef<ChatSnapshotSource | null>(null);
  if (sourceRef.current === null) sourceRef.current = new ChatSnapshotSource(bundle.snapshot, sessionSnapshot);
  const source = sourceRef.current;
  // 提交后广播：座位是 memo 的，没有这一次通知，新内容不会进到已经挂着的座位里。
  useLayoutEffect(() => {
    if (source.update(bundle.snapshot, sessionSnapshot)) source.emit();
  });

  const scroll = useMemo(() => ({
    save: (position: { anchorKey: string; anchorTop: number; scrollTop: number } | null) => {
      if (position === null) SCROLL_POSITIONS.delete(sessionId);
      else SCROLL_POSITIONS.set(sessionId, position);
    },
    read: () => SCROLL_POSITIONS.get(sessionId) ?? null,
  }), [sessionId]);

  const noop = useCallback(() => {}, []);
  // 打开文件失败必须说出来：ChatView 会弹一个「打不开」对话框，把拒绝原因照实显示。
  const openFile = useCallback((): Promise<void> => Promise.reject(new Error('这个视图还没有接文件面板')), []);
  const useConnectionState: ChatFlowSlotProps['useConnectionState'] = (selector) =>
    selector(connecting ? 'connecting' : 'connected');
  const useChatGroup: ChatFlowSlotProps['useChatGroup'] = (_key, selector) => selector(undefined);
  const useChatNodeProcess: ChatFlowSlotProps['useChatNodeProcess'] = () => undefined;
  const useChatNodeBottom: ChatFlowSlotProps['useChatNodeBottom'] = () => false;
  const useGroupHeaderAction: ChatFlowSlotProps['useGroupHeaderAction'] = () => {};
  // 不提供分组树：原件的回退是「order 里每个 key 都是一条 node」，正是我们要的。
  const useConversation: UseConversation = () => undefined as never;

  // 两级插槽：flow 交回原件自己（它再按 kind 派发 node），node 落回我们的条目渲染。
  const renderSlot: ChatFlowSlotProps['renderSlot'] = (key, ...rest): ReactNode => {
    if (key === 'conversation.chat.flow') {
      const data = rest[0] as Omit<ChatFlowSlotProps, 'useSession' | 'useChat' | 'useChatNode'>;
      // 插槽锚点必须是 display:contents：DSH 的间距/动效规则挂在
      // [data-slot="conversation.chat.flow"] 上，且靠它保住「子元素就是行」的层级；
      // 加一层真盒子会同时破坏两者。
      return (
        <div data-slot="conversation.chat.flow" style={{ display: 'contents' }}>
        <ChatFlow
          {...data}
          useSession={source.useSession}
          useChat={source.useChat}
          useChatNode={source.useChatNode}
          useChatNodeProcess={useChatNodeProcess}
          useChatNodeBottom={useChatNodeBottom}
          useChatGroup={useChatGroup}
          useConnectionState={useConnectionState}
          usePresentation={usePresentation}
          useStore={USE_STORE}
          actions={ACTIONS}
          renderSlot={renderSlot}
          renderFactorySlot={renderFactorySlot}
          loadImage={loadImage}
          t={t}
          useGroupAction={useGroupAction}
          useGroupHeaderAction={useGroupHeaderAction}
        />
        </div>
      );
    }
    const options = rest[1] as { fallback?: ReactNode } | undefined;
    if (key === 'conversation.chat.node') {
      const owner = rest[0] as { node?: { data?: { entryKey?: string } } } | undefined;
      const entryKey = owner?.node?.data?.entryKey;
      const entry = entryKey === undefined ? undefined : bundle.entries.get(entryKey);
      if (entry === undefined) return options?.fallback ?? null;
      return (
        <div data-slot="conversation.chat.node" style={{ display: 'contents' }}>
          <ChatFlowEntry entry={entry} detail={effective} entries={entries} />
        </div>
      );
    }
    if (key === 'conversation.chat.reasoning.body') {
      const body = rest[0] as { text?: string } | undefined;
      return <Markdown text={body?.text ?? ''} />;
    }
    // 其余槽（fence 图层、图片等）一律回到原件给的兜底：返回 null 会把一段
    // 本该显示的内容变成空白。
    return options?.fallback ?? null;
  };

  return (
    <div className="chatview-host" data-chatview-host>
      <div className="transcript-detail-bar">
        <span className="transcript-detail-label">过程</span>
        <div className="transcript-detail" role="group" aria-label="过程可见性">
          {PROCESS_DETAILS.map((option) => (
            <button
              key={option}
              type="button"
              className="transcript-detail-option"
              aria-pressed={option === effective}
              data-testid={`transcript-detail-${option}`}
              title={DETAIL_HINT[option]}
              onClick={() => { store.setProcess(option); }}
            >
              {DETAIL_LABEL[option]}
            </button>
          ))}
        </div>
        {flow.hidden > 0 && <span className="transcript-detail-hidden">已收起 {flow.hidden} 行过程记录</span>}
      </div>
      <div className="chatview-stage" data-chat-stage>
        <ChatView
          sessionId={sessionId}
          useSession={source.useSession}
          useChat={source.useChat}
          useConversation={useConversation}
          useSessions={(selector) => selector({ byId: { [sessionId]: { cwd: cwd ?? '' } } })}
          renderSlot={renderSlot}
          openFile={openFile}
          openExternalLink={(url) => { window.open(url, '_blank', 'noopener'); }}
          resolveFilePath={(path) => path}
          useContextMenu={() => ({ getTriggerProps: () => ({}) })}
          loadOlder={noop}
          consumeOlder={() => false}
          loadThrough={() => Promise.resolve()}
          loadImage={loadImage}
          inspectCall={noop}
          chatScroll={scroll}
          forkAt={noop}
          usePresentation={usePresentation}
          useProjection={() => undefined}
          useInteractionIds={(selector) => selector([])}
          dispatchInteraction={() => null}
          t={t}
          fileDrag={{}}
        />
        {empty === 'no-events' && (
          <p className="transcript-empty chatview-empty">{emptyHint ?? '还没有事件'}</p>
        )}
        {empty === 'no-messages' && (
          <p className="transcript-empty chatview-empty" data-testid="chatview-no-messages">
            这个会话还没有消息。在下面发一条开始。
          </p>
        )}
        {empty === 'detail-hidden' && (
          <p className="transcript-empty chatview-empty" data-testid="chatview-detail-empty">
            这个过程档位下没有可显示的内容——共 {rows.length} 行事件都收在更细的档位里，切到「详细」可以看到。
          </p>
        )}
      </div>
    </div>
  );
}
