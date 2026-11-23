// 中列与右栏之间的一条窄通道：消息里的文件引用要能打开右栏的编辑器。
//
// 为什么不把工作台的 store 传下来：Workbench 自己 new WorkbenchStore（它还要管
// 拖宽、终端、还原这些只属于那个面板的状态），而 ChatViewHost 在另一列、由
// 会话视图渲染。把它们焊在一起会让「聊天列能不能渲染」依赖「右栏开没开」。
// 这里只传一个意图，收不到就如实拒绝——不能让一次点击看起来成功了。

export interface OpenInWorkbenchRequest {
  sessionId: string;
  /** 工作区相对路径，已经由调用方解析过。 */
  path: string;
  /** 要跳到的行；没有就是只打开文件。 */
  line?: number;
}

type Listener = (request: OpenInWorkbenchRequest) => void;

const listeners = new Map<string, Set<Listener>>();

/** 订阅某个会话的打开请求；返回值取消订阅。 */
export function subscribeOpenInWorkbench(sessionId: string, listener: Listener): () => void {
  const bucket = listeners.get(sessionId) ?? new Set<Listener>();
  bucket.add(listener);
  listeners.set(sessionId, bucket);
  return () => {
    bucket.delete(listener);
    if (bucket.size === 0) listeners.delete(sessionId);
  };
}

/**
 * 把「打开这个文件」交给右栏。返回 false 表示这一列没人接（窗口太窄、右栏关着
 * 或工作台还没挂载）——调用方必须据此拒绝，而不是假装打开过。
 */
export function openInWorkbench(request: OpenInWorkbenchRequest): boolean {
  const bucket = listeners.get(request.sessionId);
  if (bucket === undefined || bucket.size === 0) return false;
  for (const listener of bucket) listener(request);
  return true;
}
