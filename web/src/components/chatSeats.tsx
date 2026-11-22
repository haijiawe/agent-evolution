// hearth 侧的「框架插槽」实现：DSH 用 cordis service 注入的这些 Hook/渲染器，
// 在这里是模块级稳定函数 + 中文字典。身份稳定是刻意的——vendored 组件全是 memo，
// 每渲染新建一个函数会把 memo 打穿，流式时会整列重渲。
import { useEffect, useRef, useState } from 'react';
import type { ReactNode } from 'react';
import { Markdown } from './Markdown';
import { UserContent } from '../vendor/chat/chat/UserContent';
import type {
  FactoryCall,
  ChatTranslate, LoadImage, PresentationPolicy, RenderFactorySlot, RenderSlot, SlotCall, UseDisclosure,
  UseGroupAction, UsePresentation,
} from '../vendor/chat/contract/slots';

const STRINGS: Record<string, string> = {
  copy: '复制',
  copied: '已复制',
  'codeBlock.title': '代码块',
  'codeBlock.wrap': '换行',
  'codeBlock.unwrap': '不换行',
  'markdown.footnotes': '脚注',
  'message.think': '思考过程',
  'row.running': '正在思考',
  'message.stopped': '已停止',
  'message.unknownBlock': '未知块',
  'json.truncated': '已截断（共 {total} 字符）',
  'message.extraBlock': '附加块',
  'message.referenceSummary': '引用：{labels}',
  'message.referenceSeparator': '、',
  'clock.md': '{m}月{d}日',
  'clock.ymd': '{y}年{m}月{d}日',
  'duration.secondUnit': '秒',
  'duration.minuteUnit': '分',
  'duration.hourUnit': '小时',
  'chat.deepDiving': '正在思考',
  'chat.deepDivingFor': '正在思考 {duration}',
  'message.compaction': '上下文压缩',
  'message.compaction.completed': '已压缩 {items} 条消息、{tokens} tokens',
  'message.compaction.expand': '展开摘要',
  'message.compaction.unavailable': '摘要不可用',
  'message.branch': '从这里分支',
  'message.branchUnavailable': '这条消息还没落定，不能分支',
  // 过程组（ChatGroupSeat）：收起后按分类拼标题，跑着时按当前活动说正在做什么。
  'message.stepProcess.done.thinking': '思考',
  'message.stepProcess.done.read': '读取文件',
  'message.stepProcess.done.readImage': '查看图片',
  'message.stepProcess.done.search': '搜索',
  'message.stepProcess.done.write': '写入文件',
  'message.stepProcess.done.edit': '编辑文件',
  'message.stepProcess.done.commands': '运行命令',
  'message.stepProcess.done.code': '写代码',
  'message.stepProcess.done.webSearch': '联网搜索',
  'message.stepProcess.done.webFetch': '抓取网页',
  'message.stepProcess.done.subagents': '派子代理',
  'message.stepProcess.done.plan': '整理计划',
  'message.stepProcess.done.questions': '提问',
  'message.stepProcess.done.tools': '调用工具',
  'message.stepProcess.done.context': '读上下文',
  'message.stepProcess.thinking': '正在思考',
  'message.stepProcess.read': '正在读取文件',
  'message.stepProcess.readImage': '正在查看图片',
  'message.stepProcess.search': '正在搜索',
  'message.stepProcess.write': '正在写入文件',
  'message.stepProcess.edit': '正在编辑文件',
  'message.stepProcess.commands': '正在运行命令',
  'message.stepProcess.code': '正在写代码',
  'message.stepProcess.webSearch': '正在联网搜索',
  'message.stepProcess.webFetch': '正在抓取网页',
  'message.stepProcess.subagents': '正在派子代理',
  'message.stepProcess.plan': '正在整理计划',
  'message.stepProcess.questions': '正在提问',
  'message.stepProcess.tools': '正在调用工具',
  'message.stepProcess.context': '正在读上下文',
  'message.stepProcess.prepare.tools': '准备调用工具',
  'message.stepProcess.sharedPrefix': '',
  'message.stepProcess.joinTwo': '{first}、{second}',
  'message.stepProcess.comma': '、',
  'message.stepProcess.more': '{title} 等',
  'message.turnProcess.separator': ' · ',
  // 右侧回合轨（TurnNavigator 原件）：刻度按钮的无障碍名与提示框标题。
  'chat.turnNavigation.label': '回合导航',
  'chat.turnNavigation.jump': '跳到第 {turn} 轮',
  'chat.turnNavigation.jumpLoad': '跳到第 {turn} 轮（需要先载入历史）',
  'chat.turnNavigation.turn': '第 {turn} 轮',
  // 会话统计条（StatsPills 原件）：只接活动条，用量条等契约写清 inputTokens
  // 是否已含缓存读取再接。
  'stats.counts': '{turns} 轮 · {steps} 步',
  'stats.dialog.title': '会话活动',
  'stats.dialog.llmTime': '模型用时',
  'stats.dialog.toolTime': '工具用时',
  'stats.dialog.ttft': '首字延迟',
  'stats.dialog.speed': '解码速度',
  'stats.dialog.usageTitle': '用量',
  'stats.cacheHit': '缓存命中 {percent}%',
  'duration.compactSeconds': '{seconds} 秒',
  'duration.compactMinutes': '{minutes} 分 {seconds} 秒',
  'message.tokensPerSecond': '{tps} tokens/秒',
  // ChatView 外壳自己的句子：贴底按钮、打开文件失败对话框。缺一条界面上就出现
  // 原始键名（t 的兜底是回键名），所以随宿主一起补齐。
  'chat.toBottom': '回到最新',
  'fileOpen.title': '打不开这个文件',
  'fileOpen.unknown': '原因不明。',
  close: '关闭',
  cancel: '取消',
  retry: '重试',

  // ── 下面这一组是 vendored 组件用到、而字典里一直缺的键 ──────────────────
  // t 的兜底是「找不到就把键原样返回」，所以缺一条就是界面上出现
  // `message.turnUsage.title` 这种原始键名。回合尾的用量对话框就这样漏了整整
  // 一套文案：面板能打开、数字也在，标题与每行标签全是键名。这里补齐渲染路径上
  // 用到的全部键；参数名照各组件调用点写，改文案不用改组件。
  'message.turnUsage.title': '本轮用量',
  'message.turnUsage.model': '模型',
  'message.turnUsage.consumed': '用量 {total}',
  'message.turnUsage.count': '{count} tokens',
  'message.turnUsage.cacheHit': '缓存命中',
  'message.turnUsage.input': '输入（未命中缓存）',
  'message.turnUsage.cacheRead': '缓存读取',
  'message.turnUsage.cacheWrite': '缓存写入',
  'message.turnUsage.output': '输出',
  'message.turnUsage.reasoning': '（其中思考 {tokens}）',
  'number.groupSeparator': ',',
  'number.thousand': '{value}K',
  'number.million': '{value}M',
  'duration.milliseconds': '{milliseconds} 毫秒',
  'message.turnError': '这一轮失败了',
  'message.taskStopped': '任务已停止',
  'message.maxTokens': '达到输出上限',
  'message.maxTokens.hint': '这一轮写到了模型的输出上限；可以让我接着写。',
  'message.failure.auth': '认证失败',
  'message.failure.interrupted': '被中断',
  'message.failure.quota': '额度用完了',
  'message.failure.accountSignedOut': '账号已退出登录',
  'message.failure.accountSignInRequired': '需要先登录',
  'message.retry.status': '{label}（第 {retry}/{maximum} 次，{seconds} 秒）',
  'message.retry.active': '正在重试',
  'message.retry.cancelled': '重试已取消',
  'message.retry.started': '重试已发出',
  'message.retry.scheduled': '等待重试',
  'message.retry.delay': '延迟',
  'message.retry.failure': '失败原因',
  'message.turnProcess.worked': '这一轮做了什么',
  'message.turnProcess.took': '这一轮做了什么',
  'message.turnProcess.failed': '这一轮失败了',
  'message.trigger.explanation': '这条消息触发了这一步。',
  'message.toolsAdded': '新增工具：{names}',
  'message.toolsRemoved': '移除工具：{names}',
  'message.toolsChanged': '工具变了：+{added} −{removed}',
  'message.toolsAddedCount': '新增 {count} 个工具',
  'message.toolsRemovedCount': '移除 {count} 个工具',
  'message.context.catalog.more': '还有 {count} 条',
  'message.context.catalog.replaced': '工具目录已被替换',
  'message.context.snapshot.supersedes': '这份快照取代了更早的上下文',
  'message.context.relay.from': '转自 {session}',
  'message.context.recall.counts': '保留 {retained} 条，省略 {omitted} 条',
  'message.context.recall.truncated': '（已截断）',
  'message.compaction.commandTitle': '压缩命令',
  'message.compaction.running': '正在压缩',
  'message.unknownSurface': '未知的界面类型：{type}',
  'command.title': '命令',
  'command.running': '正在执行',
  'command.done': '已执行',
  'command.failed': '执行失败',
  'row.failed': '失败',
};

export const t: ChatTranslate = (key, params) => {
  const template = STRINGS[key] ?? key;
  if (!params) return template;
  return template.replace(/\{(\w+)\}/g, (whole, name: string) => {
    const value = params[name];
    return value === undefined ? whole : String(value);
  });
};

export const useDisclosure: UseDisclosure = () => {
  const [expanded, setExpanded] = useState(false);
  return { expanded, setExpanded, toggle: () => setExpanded((v) => !v) };
};

/**
 * hearth 没有 DSH 的整套呈现策略：settled 的思考也允许预览首行；整回合折叠关掉
 * （档位在行投影层 rows.ts 做，组件层再折一次会双折）；过程组按「收起」呈现。
 */
export const POLICY = {
  settledReasoningPreview: true,
  foldCompletedTurns: false,
  foldedReplies: 'all',
  stepGrouping: 'collapsed',
  collapseTiming: 'next-input',
  liveProcessDetail: false,
  // 呈现档位。hearth 的「详细/精简」是行投影层的三档，不是 DSH 的两个 transcript
  // 视图；这里给 'full' 只是让原件里「是否缩略」的分支取不缩略的一侧。
  mode: 'full',
} as const satisfies PresentationPolicy;
export const usePresentation: UsePresentation = (selector) => selector(POLICY);

/**
 * 被藏起来的节点在点击时现身（DSH 用它绑定「点了就展开」）。我们没有搬 motion
 * 引擎，只挂一个原生 click 监听；返回 ref 对象，与 DSH 原版形状一致。
 */
export const useGroupAction: UseGroupAction = (hidden, reveal) => {
  const ref = useRef<HTMLDivElement | null>(null);
  const revealRef = useRef(reveal);
  revealRef.current = reveal;
  useEffect(() => {
    const node = ref.current;
    if (!hidden || node === null) return;
    const onClick = (): void => { revealRef.current(); };
    node.addEventListener('click', onClick);
    return () => { node.removeEventListener('click', onClick); };
  }, [hidden]);
  return ref;
};

// 日志里还没有图片块（events-v1 没有 image 附件事件），图片插槽先不画；
// 搬 image 组件时在这里接 /api/sessions/{id}/files 通路。
export const renderSlot: RenderSlot = ((key: string, ...rest: readonly unknown[]) => {
  if (key === 'conversation.chat.reasoning.body') {
    // 泛型 K 与 props 的判别联合在回调参数位置不相关，TS 窄不动；按键取成员。
    const body = rest[0] as Omit<Extract<SlotCall, { key: 'conversation.chat.reasoning.body' }>, 'key'>;
    return <Markdown text={body.text} />;
  }
  // 没实现的键回落到原件给的兜底。之前这里返回 null，于是 ChatView 自己画的
  // 围栏代码块（带复制按钮与 diff 图层）整块消失——空白看起来像「日志里没有」，
  // 其实是插槽吞了。回落到 fallback 至少是原件本来要画的东西。
  const options = rest[1] as { readonly fallback?: ReactNode } | undefined;
  return options?.fallback ?? null;
}) as RenderSlot;

// 用户正文与推理正文都是「一段文本」，两种槽用同一个实现；判别联合在回调参数
// 位置不相关，所以按键取成员，而不是指望 TS 收窄。
export const renderFactorySlot: RenderFactorySlot = (key, props) => {
  if (key === 'conversation.chat.user.content') {
    // 正文交给 DSH 原件 UserContent：它负责气泡里的排版、附件与引用标签。
    // 之前这里回一个 <p class="user-text">，于是气泡皮（UserMessageBubble）
    // 根本没被用上——真机截图里用户消息是右对齐的一行裸字，没有底色和圆角。
    const body = props as Omit<Extract<FactoryCall, { key: 'conversation.chat.user.content' }>, 'key'>;
    const contentProps = {
      content: body.content,
      loadImage: body.loadImage,
      facts: body.facts ?? {},
      interactive: body.interactive ?? false,
      renderSlot,
      renderFactorySlot,
      t,
    } as unknown as Parameters<typeof UserContent>[0];
    return <UserContent {...contentProps} />;
  }
  if (key === 'conversation.user.text') {
    // UserContent 把正文交给这个槽，气泡壳由它自己画。
    const text = props as unknown as { text: string };
    return <p className="user-text">{text.text}</p>;
  }
  const body = props as Omit<Extract<FactoryCall, { key: 'conversation.chat.reasoning.content' }>, 'key'>;
  return <p className="user-text">{body.text}</p>;
};

export const loadImage: LoadImage = () => Promise.reject(new Error('hearth 还没有图片附件通路'));
