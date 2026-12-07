// 行投影 → DSH 的 ChatSnapshot。
//
// DSH 的 ChatView 不认识「我们的行」：它读的是一个按稳定 key 索引的节点快照
// （order + nodes + locations + navigation + timeline）。这个文件就是那座桥：
// 把 chatEntries.ts 已经分好组的条目一格一个地包成节点，key 沿用条目 key。
//
// 节点种类只有一个 `entry`：DSH 里每个业务包注册自己的 kind 与渲染器，
// 而我们所有节点的渲染都是同一个回落（ChatFlowEntry），所以没必要为了「看起来
// 像 DSH」而把同一件事拆成十七个 kind。kind 只影响 renderSlot 的查表键。
//
// 订阅：DSH 的节点 store 是可订阅的（每个座位只在自己那个 key 变化时重渲染）。
// 我们做不到那么细——一份快照是一次性折出来的，任何一个事件都会换掉整份。
// 但必须真的能通知：座位是 memo 的，光靠宿主重渲染传新 props 传不进去（它们的
// props 全是稳定引用），所以这里给一份可订阅的 source，由宿主在提交后广播。
import { useSyncExternalStore } from 'react';
import type { ChatEntry } from './chatEntries';
import { entryFirstRow, railItemsOf } from './chatEntries';
import type { ChatConversationViewNode } from '../../vendor/chat/contract/chat-nodes';
import type {
  ChatNodeProcessSource,
  ChatNodeSource,
  ChatSnapshot,
  ChatTurnProcessPresentation,
} from '../../vendor/chat/contract/snapshot';
import type { ObservableSnapshot } from '../../vendor/chat/shims/store';
import type { ConversationTimelineSnapshot } from '../../vendor/chat/contract/conversation';
import type {
  SessionSnapshot,
  UseChat,
  UseChatNode,
  UseSession,
} from '../../vendor/chat/contract/slots';

/** 折好的快照，外加「key → 条目」这张表：渲染回落时按它把节点换回条目。 */
export interface ChatSnapshotBundle {
  readonly snapshot: ChatSnapshot;
  readonly entries: ReadonlyMap<string, ChatEntry>;
}

const EMPTY_LIST: readonly never[] = [];
const EMPTY_TIMELINE: ConversationTimelineSnapshot = { turnOrder: EMPTY_LIST, turns: new Map() };

function emptySource(): ObservableSnapshot<readonly never[]> {
  return { getSnapshot: () => EMPTY_LIST, subscribe: () => () => {} };
}

function nodeSource(
  nodes: ReadonlyMap<string, ChatConversationViewNode>,
  key: string,
): ChatNodeSource {
  return {
    getSnapshot: () => nodes.get(key),
    // 数据变化由 ChatSnapshotSource 统一广播；按 key 的细粒度订阅我们没有。
    subscribe: () => () => {},
  };
}

function processSource(): ChatNodeProcessSource {
  return {
    getSnapshot: (): ChatTurnProcessPresentation | undefined => undefined,
    subscribe: () => () => {},
  };
}

/** 条目集 → ChatSnapshot。纯函数，同一份条目集总是折出同样形状。 */
export function chatSnapshotOf(entries: readonly ChatEntry[]): ChatSnapshotBundle {
  const byKey = new Map<string, ChatEntry>();
  const nodes = new Map<string, ChatConversationViewNode>();
  const order: string[] = [];
  for (const entry of entries) {
    byKey.set(entry.key, entry);
    order.push(entry.key);
    nodes.set(entry.key, {
      key: entry.key,
      kind: 'entry',
      data: { entryKey: entry.key },
      target: 'chat',
      // 锚点取条目里第一行的序号：滚动控制器用它把「这一屏从哪个 seq 开始」
      // 报给服务端分页。我们没有分页，但这个数仍然是真实的。
      anchorSeq: entryFirstRow(entry).seq,
      // 位置：我们不做 DSH 的 turn/step 位置索引（ChatNodeSeat 只用它判断
      // 整回合折叠，而那一层我们关掉了），所以统称会话级。
      location: { kind: 'session' },
      visibility: 'visible',
    });
  }

  const navigation = railItemsOf(entries).map((item) => ({
    turn: item.turn,
    anchorKey: item.key,
    prompt: item.prompt,
    response: item.response,
  }));

  const snapshot: ChatSnapshot = {
    order,
    nodes: {
      get: (key) => nodes.get(key),
      source: (key) => nodeSource(nodes, key),
      bottomSource: () => ({ getSnapshot: () => false, subscribe: () => () => {} }),
      turnDataSource: () => emptySource(),
      processSource: () => processSource(),
      values: () => [...nodes.values()],
    },
    locations: {
      getTurn: () => EMPTY_LIST,
      getStep: () => EMPTY_LIST,
    },
    navigation: { items: () => navigation },
    timeline: EMPTY_TIMELINE,
    legacy: {
      nodes: EMPTY_LIST,
      turnTimings: new Map(),
      turnEnds: new Map(),
      partial: null,
      runningCalls: EMPTY_LIST,
    },
  };
  return { snapshot, entries: byKey };
}

/**
 * 一份可订阅的宿主状态。ChatView 与它的座位通过它读快照，宿主在每次提交后
 * 广播一次，memo 掉的座位才会重新读。
 *
 * 为什么用 useSyncExternalStore 而不是「宿主重渲染就够」：座位组件的 props
 * 全是稳定引用（nodeKey 是字符串、store 与钩子是常量），React.memo 会跳过它们，
 * 于是即使宿主重渲染，座位也不会重读节点——真机上的表现就是消息不再更新。
 */
export class ChatSnapshotSource {
  private chatSnapshot: ChatSnapshot;
  private sessionSnapshot: SessionSnapshot;
  /** 已经广播出去的那份快照；相同就不再通知（否则每次提交都白重渲一遍）。 */
  private announced: ChatSnapshot;
  private readonly listeners = new Set<() => void>();

  constructor(chat: ChatSnapshot, session: SessionSnapshot) {
    this.chatSnapshot = chat;
    this.sessionSnapshot = session;
    this.announced = chat;
  }

  readonly getChat = (): ChatSnapshot => this.chatSnapshot;
  readonly getSession = (): SessionSnapshot => this.sessionSnapshot;

  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  /**
   * 换成新的两份快照。返回是否真的变了：调用方据此决定要不要广播——没变的
   * 广播会自激（订阅者重渲染 → 宿主重渲染 → 再广播）。
   */
  update(chat: ChatSnapshot, session: SessionSnapshot): boolean {
    const changed = chat !== this.chatSnapshot || !sameSession(session, this.sessionSnapshot);
    this.chatSnapshot = chat;
    this.sessionSnapshot = session;
    return changed;
  }

  emit(): void {
    for (const listener of [...this.listeners]) listener();
  }

  /**
   * 广播一次「渲染期已经换上的那份快照」。
   *
   * 为什么不是「变没变才广播」由调用方判断：真正要紧的不是有没有变，而是有没有
   * 人还没被告知。宿主在渲染期就把新快照换上去（子组件第一次渲染必须看见它，
   * 否则恢复阅读位置时看到的是一份空转录，见 ChatViewHost 的注释），提交后统一
   * 通知一次订阅者。重复通知没有代价：同一个快照再发一次，useSyncExternalStore
   * 拿到同样的引用，React 不会重渲。
   */
  announce(): void {
    if (this.chatSnapshot === this.announced) return;
    this.announced = this.chatSnapshot;
    this.emit();
  }

  readonly useChat: UseChat = (selector) => selector(useSyncExternalStore(
    this.subscribe, this.getChat, this.getChat,
  ));

  readonly useSession: UseSession = (selector) => selector(useSyncExternalStore(
    this.subscribe, this.getSession, this.getSession,
  ));

  readonly useChatNode: UseChatNode = ((key: string, selector?: (node: unknown) => unknown) => {
    const chat = useSyncExternalStore(this.subscribe, this.getChat, this.getChat);
    const node = chat.nodes.get(key);
    return selector === undefined ? node : selector(node);
  }) as UseChatNode;
}

/** 会话快照的逐字段比较：字段少，比引用更诚实（宿主每次都会新建一个对象）。 */
export function sameSession(left: SessionSnapshot, right: SessionSnapshot): boolean {
  return left.running === right.running
    && left.openState === right.openState
    && left.openError === right.openError
    && left.hasMore === right.hasMore
    && left.loadingOlder === right.loadingOlder
    && left.historyLoadStatus === right.historyLoadStatus
    && left.historyWasPartial === right.historyWasPartial
    // 待提交回声按元素引用比：数组每次都是新的，比数组本身会让「什么都没变」
    // 也判成变了，于是每个事件都广播一次、整列重渲。
    && sameList(left.pendingSubmissions, right.pendingSubmissions);
}

function sameList<T>(left: readonly T[], right: readonly T[]): boolean {
  if (left === right) return true;
  if (left.length !== right.length) return false;
  for (let index = 0; index < left.length; index += 1) {
    if (left[index] !== right[index]) return false;
  }
  return true;
}
