// 替身：DSH 的 @deepseek-ai/dsh-agent/types 只在 ChatView 里用到一个 InboxState。
// 主理人按 ChatView 实际读到的字段写得足够宽（next-step 的条目按 user 消息读），
// 没有照抄整个 agent 包——那个包在 asar 里，但它的 import 闭包会把整个平台拉进来。
export interface InboxSteerSource {
  readonly kind: string;
  readonly rpcId?: string;
}

export interface InboxEntry {
  readonly id?: string;
  readonly source: InboxSteerSource;
}

export interface InboxState {
  readonly 'next-step': readonly InboxEntry[];
}
