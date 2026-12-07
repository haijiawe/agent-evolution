// 状态栏是一行小字：读者要的是「现在什么状态、连着没有」，不是调试 dump。
// 会话 id 退到 footer 的 title（悬停可见，事实还在）；序号弱化成等宽小字——
// 它同时是重连游标，停住不动时值得看一眼，但不该和状态词抢注意力。
// 连接状态与重新同步提示是这一行必须承载的事实，任何版式改动都不能删。
import type { SessionDetail } from '../../api/core/types';
import { t as ui } from '../../i18n';


export interface StatusBarProps {
  session: SessionDetail | null;
  sessionId: string;
  status: string;
  lastSeq: number;
  connecting: boolean;
  needsResync: boolean;
  streamError: string | null;
}

// 状态词说中文，与 SessionHeader 的连接词共用一套说法；原始值留在 title 里，
// 调试时悬停可见。未知状态原样显示——未知是数据，不是可以吞掉的错误。
const STATUS_WORDS: Record<string, string> = {
  idle: 'status.idle',
  running: 'status.running',
  awaiting_approval: 'status.awaitingApproval',
  ended: 'status.ended',
  aborted: 'status.aborted',
};

export function StatusBar({
  session,
  sessionId,
  status,
  lastSeq,
  connecting,
  needsResync,
  streamError,
}: StatusBarProps) {
  const connection = needsResync ? ui('status.resync') : connecting ? ui('status.connecting') : ui('status.live');
  // 颜色类名用稳定的英文键：styles.css 的 .conn-live / .conn-connecting /
  // .conn-resyncing 认的是它们。早先拼的是 conn-在线 这种中文类名，一条都
  // 匹配不上，连接状态的颜色从来没亮过。
  const connKey = needsResync ? 'resyncing' : connecting ? 'connecting' : 'live';
  const word = STATUS_WORDS[status] !== undefined ? ui(STATUS_WORDS[status]) : status;
  return (
    <footer className="status-bar" title={ui('statusbar.session', { id: sessionId })}>
      <span className={`status-dot status-${status}`} aria-hidden="true" />
      <span className="status-item status-mode" title={ui('statusbar.status', { status })}>{word}</span>
      <span className="status-item status-model" title={ui('ui.98fd0cbd9c')}>{session?.model ?? '—'}</span>
      <span className="status-item mono status-seq" title={ui('ui.8250ec1349')}>{ui('ui.6cd7c92cbd')}{String(lastSeq)}
      </span>
      <span className={`status-item conn conn-${connKey}`}>{connection}</span>
      {streamError !== null && (
        <span className="status-item status-error" title={streamError}>{streamError}</span>
      )}
    </footer>
  );
}
