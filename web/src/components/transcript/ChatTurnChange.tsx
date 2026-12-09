// 回合尾里的「本轮改动」：聊完一轮后，读者先看到改了几个文件、加减多少行，
// 再决定要不要把右栏切到逐文件列表。这里只报日志已经写下的数字；没有写文件的
// 轮不会走到这里。
import type { TurnChangeTurn } from '../../state/transcript/turnChanges';
import { t as ui, fileUnit, turnChangeText } from '../../i18n';


function previewOf(turn: TurnChangeTurn): string {
  const first = turn.files.slice(0, 2).map((file) => file.path).join(' · ');
  return turn.files.length > 2 ? ui("dyn.11d337a039", { v1: first, v2: String(turn.files.length) }) : first;
}

export function ChatTurnChange({
  turn,
  onOpen,
}: {
  turn: TurnChangeTurn;
  onOpen: (turn: number) => void;
}) {
  const label = ui("dyn.ddc59861ab", { v1: String(turn.turn), v2: String(turn.files.length), v3: String(turn.added), v4: String(turn.removed) });
  const total = Math.max(1, turn.added + turn.removed);
  const addWidth = (turn.added / total) * 100;
  const delWidth = (turn.removed / total) * 100;
  return (
    <button
      type="button"
      className="chat-turn-change"
      aria-label={ui("dyn.e3606fb0a5", { v1: label })}
      title={ui('ui.95b8086387')}
      onClick={() => {
        onOpen(turn.turn);
      }}
    >
      <span className="chat-turn-change-kicker">{turnChangeText(turn.turn)}</span>
      <span className="chat-turn-change-count">
        <b>{String(turn.files.length)}</b>{fileUnit(turn.files.length)}</span>
      <span className="chat-turn-change-add">+{String(turn.added)}</span>
      <span className="chat-turn-change-del">−{String(turn.removed)}</span>
      {(turn.added > 0 || turn.removed > 0) && (
        <span className="chat-turn-change-bar" aria-hidden="true">
          <i className="is-add" style={{ width: `${String(addWidth)}%` }} />
          <i className="is-del" style={{ width: `${String(delWidth)}%` }} />
        </span>
      )}
      <span className="chat-turn-change-paths">{previewOf(turn)}</span>
      <span className="chat-turn-change-open">{ui('ui.1ad568e619')}</span>
    </button>
  );
}
