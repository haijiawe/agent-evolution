// 会话头：44px 一行，从 SessionView.tsx 里那段旧 head 升级而来。
//
// 旧头只有「返回 / 会话 id / 工作区 / 目标 / 压缩块数」；这里换成契约里的形状：
// 返回、状态点 + 中文状态词、标题、工作台切换器、模型名（muted）、右栏开关。
// GoalPill 与压缩块计数不在这个组件里 —— 它们属于会话正文的账，留给人做集成。
//
// 版式与交互参考 DSH 0.2.2-rc.5（MIT）：
//   @deepseek-ai/dsh-client-ui-conversation   src/client/skeleton/ConversationRoot.module.css
//   @deepseek-ai/dsh-client-ui-sidebar-right  src/client/shell/ExpandButton.tsx
//       「展开右栏」的按钮坐在会话头自己的角落里，右栏收起时会话不因为一个
//       隐藏的面板损失任何宽度。
//   @deepseek-ai/dsh-client-ui-chat           src/client/chat/ChatView.module.css
// 没有搬品牌资产：Montserrat 字体、running-whale 图、DSH 名称与徽标都不在这里。
import { useEffect, useState } from 'react';
import type { WorkbenchInfo } from '../api/protocol';
import { WorkbenchPicker } from './WorkbenchPicker';
import '../styles/header.css';
import { t as ui } from '../i18n';


/** 会话头的连接状态。四个词各对应一句中文，见 STATUS_WORDS。 */
export type SessionHeaderStatus = 'connecting' | 'live' | 'resync' | 'ended';

// 状态词与 StatusBar 里那两个词（连接中／重新同步中）共用一套说法，读者在页头
// 和页脚看到的是同一件事。'ended' 不是错误：会话结束了，日志还在。
const STATUS_WORDS: Record<SessionHeaderStatus, string> = {
  connecting: 'status.connecting',
  live: 'status.live',
  resync: 'status.resync',
  ended: 'status.ended',
};

export interface SessionHeaderProps {
  /** 会话标题；空串时显示会话 id 由调用方决定，这里不做兜底猜测。 */
  title: string;
  status: SessionHeaderStatus;
  /** 日志记录的工作台 slug；null 表示这份日志没有这个字段。 */
  workbench: string | null;
  packs: WorkbenchInfo[];
  model: string;
  /**
   * 会话详情还没读回来。工作台与模型都来自那份详情，读回来之前两处都写
   * 「读取中…」而不是「未记录」：后者是一句关于日志的断言，此刻还没读它。
   */
  loading?: boolean;
  /** 一次工作台切换还在飞。 */
  switching: boolean;
  /** 切换被服务端拒绝的理由，原样显示。 */
  switchError: string | null;
  rightOpen: boolean;
  /**
   * 右栏真的存在时才画这个开关（默认存在）。窄屏的右栏是滑出层，也存在；
   * 只有面板从未挂载、按下去不会发生任何事时才传 false。
   */
  rightAvailable?: boolean;
  onToggleRight(): void;
  onSwitch(slug: string): void;
  /** Rename the session. Absent when the host has no rename endpoint. */
  onRename?(title: string): void;
  /** The Morrow panels promoted into the production shell. */
  onOpenSearch?(): void;
  /** 打开右栏的「详情」页：工具、子代理、交付、成本和团队。 */
  onOpenDetails?(): void;
  onOpenMemory?(): void;
  onOpenSchedules?(): void;
  onOpenGoal?(): void;
  onOpenInbox?(): void;
  onOpenMaintenance?(): void;
  onBack(): void;
}

export function SessionHeader({
  title,
  status,
  workbench,
  packs,
  model,
  loading = false,
  switching,
  switchError,
  rightOpen,
  rightAvailable = true,
  onToggleRight,
  onSwitch,
  onRename,
  onOpenSearch,
  onOpenDetails,
  onOpenMemory,
  onOpenSchedules,
  onOpenGoal,
  onOpenInbox,
  onOpenMaintenance,
  onBack,
}: SessionHeaderProps) {
  const word = ui(STATUS_WORDS[status]);
  const rightLabel = rightOpen ? ui('header.collapseRight') : ui('header.expandRight');
  const [renaming, setRenaming] = useState(false);
  const [draft, setDraft] = useState(title);
  useEffect(() => setDraft(title), [title]);
  const commit = (): void => {
    const next = draft.trim();
    setRenaming(false);
    if (next !== '' && next !== title) onRename?.(next);
  };
  return (
    <header className="hs-head" data-testid="session-header">
      <button
        type="button"
        className="button button-ghost hs-back"
        title={ui('ui.dcdc8dd239')}
        onClick={onBack}
      >{ui('ui.f9031edeed')}</button>

      {/* 状态：点是装饰，词才是标签。四种状态各有自己的中文，屏幕阅读器读到的
          与眼睛看到的同一个词。 */}
      <span
        className={`hs-status hs-status-${status}`}
        data-testid="session-status"
        title={ui("dyn.bebfc5bfbf", { v1: word })}
      >
        <span className={`hs-dot hs-dot-${status}`} aria-hidden="true" />
        <span className="hs-status-word">{word}</span>
      </span>

      {renaming && onRename ? (
        <input
          className="hs-title-input"
          data-testid="session-title-input"
          value={draft}
          // eslint-disable-next-line jsx-a11y/no-autofocus
          autoFocus
          maxLength={60}
          onChange={(event) => setDraft(event.target.value)}
          onBlur={commit}
          onKeyDown={(event) => {
            if (event.key === 'Enter') commit();
            if (event.key === 'Escape') {
              setDraft(title);
              setRenaming(false);
            }
          }}
        />
      ) : (
        <h1 className="hs-title" data-testid="session-header-title" title={title}>
          {title}
        </h1>
      )}
      {onRename && !renaming && (
        <button
          type="button"
          className="button button-ghost hs-rename"
          data-testid="session-rename"
          title={ui('重命名')}
          aria-label={ui('重命名')}
          onClick={() => setRenaming(true)}
        >
          ✎
        </button>
      )}

      <WorkbenchPicker
        value={workbench}
        packs={packs}
        disabled={switching}
        loading={loading}
        error={switchError}
        onPick={onSwitch}
      />

      {/* 模型名是 muted 的：它在页头是背景信息，不是可以点的东西。空串时写
          「未记录」而不是留白，与工作台那条规则一致 —— 不知道就说不知道。 */}
      <span
        className="hs-model"
        data-testid="session-header-model"
        title={loading ? ui("dyn.98dd3c1978") : model === '' ? ui("dyn.812b79c048") : ui("dyn.602bf38357", { v1: model })}
      >
        {loading ? ui("ui.f950213ab7") : model === '' ? ui("dyn.f1b46a8c5d") : model}
      </span>

      {(onOpenSearch !== undefined ||
        onOpenDetails !== undefined ||
        onOpenMemory !== undefined ||
        onOpenSchedules !== undefined ||
        onOpenGoal !== undefined ||
        onOpenInbox !== undefined ||
        onOpenMaintenance !== undefined) && (
        <div className="hs-tools" role="group" aria-label={ui('会话工具')}>
          {onOpenSearch !== undefined && (
            <button
              type="button"
              className="button button-ghost hs-tool"
              data-testid="session-open-search"
              title={ui('ui.2b01bb6291')}
              aria-label={ui('搜索')}
              onClick={onOpenSearch}
            >
              {ui('搜索')}
            </button>
          )}
          {onOpenDetails !== undefined && (
            <button
              type="button"
              className="button button-ghost hs-tool"
              data-testid="session-open-details"
              title={ui('ui.sessionDetails.title')}
              aria-label={ui('ui.sessionDetails.title')}
              onClick={onOpenDetails}
            >
              {ui('ui.sessionDetails')}
            </button>
          )}
          {onOpenMemory !== undefined && (
            <button
              type="button"
              className="button button-ghost hs-tool"
              data-testid="session-open-memory"
              title={ui('记忆')}
              aria-label={ui('记忆')}
              onClick={onOpenMemory}
            >
              {ui('记忆')}
            </button>
          )}
          {onOpenGoal !== undefined && (
            <button
              type="button"
              className="button button-ghost hs-tool"
              data-testid="session-open-goal"
              title={ui('目标')}
              aria-label={ui('目标')}
              onClick={onOpenGoal}
            >
              {ui('目标')}
            </button>
          )}
          {onOpenSchedules !== undefined && (
            <button
              type="button"
              className="button button-ghost hs-tool"
              data-testid="session-open-schedules"
              title={ui('定时')}
              aria-label={ui('定时')}
              onClick={onOpenSchedules}
            >
              {ui('定时')}
            </button>
          )}
          {onOpenInbox !== undefined && (
            <button
              type="button"
              className="button button-ghost hs-tool"
              data-testid="session-open-inbox"
              title={ui('队列')}
              aria-label={ui('队列')}
              onClick={onOpenInbox}
            >
              {ui('队列')}
            </button>
          )}
          {onOpenMaintenance !== undefined && (
            <button
              type="button"
              className="button button-ghost hs-tool"
              data-testid="session-open-maintenance"
              title={ui('tool.worktree')}
              aria-label={ui('tool.worktree')}
              onClick={onOpenMaintenance}
            >
              {ui('tool.worktree')}
            </button>
          )}
        </div>
      )}

      {rightAvailable && (
        <button
          type="button"
          className="button button-ghost hs-right"
          data-testid="session-right-toggle"
          aria-pressed={rightOpen}
          aria-label={rightLabel}
          title={rightLabel}
          onClick={onToggleRight}
        >
          {/* 面板图标，与左栏的收纳图标互为镜像 —— 同一个动作，另一条边。 */}
          <span aria-hidden="true">▤</span>
        </button>
      )}
    </header>
  );
}
