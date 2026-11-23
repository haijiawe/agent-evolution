// Message composer. Enter sends, Shift+Enter is a newline.
//
// 版式是整宽卡片、上下两段：输入区独占一行，工具条（附件在左、发送在右）在
// 下面一行。旧版式把三者排在同一行，右栏开着、中列约 480px 时输入框被挤到
// 约 190px——输入是这张卡片的主角，任何宽度下都不许给它让位。覆盖样式在
// styles/composer.css（styles.css 是共享文件，不动）。
//
// While a turn is running the box does not close: the same Enter steers that
// turn (§4.10) instead of opening the next one, and a Stop button asks it to
// end (§4.9). Two turns still cannot overlap on one session.
//
// Files: the picker gives the composer `File` objects, and attachments.ts turns
// them into the bytes POST /messages accepts. Nothing about encoding, kinds or
// size caps is decided here — this file only renders what that module decided,
// so a refusal is always a sentence the user can read rather than a file that
// vanished.
import { useEffect, useRef, useState } from 'react';
import type { ChangeEvent } from 'react';
import type { OutgoingAttachment } from '../api/client';
import {
  addFiles,
  formatBytes,
  MAX_ATTACHMENT_BYTES,
  MAX_ATTACHMENTS,
  removeAttachment,
  toAttachments,
  type AttachmentRefusal,
  type DraftAttachment,
} from '../state/attachments';
import { onAskRequested, snippetFor } from '../state/ask';
import { runSlash } from '../state/slash';

export interface ComposerProps {
  /** True while the composer must not accept input (an approval is pending). */
  disabled: boolean;
  disabledReason?: string;
  /**
   * Resolves true when the message was accepted; the draft — text *and* files —
   * is cleared then, and only then.
   */
  onSend: (text: string, attachments: OutgoingAttachment[], plan: boolean) => Promise<boolean>;
  /** True while a turn is running: Enter steers it rather than sending. */
  running?: boolean;
  /** Resolves true when the text was appended to the running turn. */
  onSteer?: (text: string) => Promise<boolean>;
  /** Ask the running turn to stop; absent hides the Stop button. */
  onStop?: () => Promise<boolean>;
}

const PICKER_HINT = `图片与 .diff/.patch 文件，每个最大 ${formatBytes(MAX_ATTACHMENT_BYTES)}，每条消息 ${String(MAX_ATTACHMENTS)} 个`;

export function Composer({
  disabled,
  disabledReason,
  onSend,
  running = false,
  onSteer,
  onStop,
}: ComposerProps) {
  const [draft, setDraft] = useState('');
  const [sending, setSending] = useState(false);
  const [stopping, setStopping] = useState(false);
  const [attachments, setAttachments] = useState<DraftAttachment[]>([]);
  const [refusals, setRefusals] = useState<AttachmentRefusal[]>([]);
  // 计划模式不是会话状态，只是这条消息的意图：打开时本条消息带 plan:true，
  // 代理这一回合只能看、不能写。它不写进任何地方，所以刷新页面就回到关闭——
  // 一个悄悄留在打开位置的「只读」开关，会让下一条消息莫名其妙地不能改文件。
  const [plan, setPlan] = useState(false);
  // 一条斜杠命令的回话（切换结果、命令列表、没有这个命令）。它不进会话日志：
  // 命令是界面的，不是发给模型的话。下一次输入就清掉，免得旧提示当过期的状态读。
  const [notice, setNotice] = useState('');
  const [reading, setReading] = useState(false);
  // The refs, not the state, are the guard. React commits discrete events
  // between events a browser delivers, so `sending` is enough for real input —
  // but two dispatches inside one act() (a double click in a test, or any
  // future caller that batches) both read the old state and both reach the
  // network. ApprovalDialog learned this first; the composer matches it.
  const sendingRef = useRef(false);
  // 编辑器把选区交过来时要聚焦到这里，并把光标放到末尾：那段代码是问题前面的
  // 引用，光标必须落在它后面，否则用户一敲字就把引用切断了。
  const area = useRef<HTMLTextAreaElement | null>(null);
  const stoppingRef = useRef(false);
  // A pick is read asynchronously, so the handler must append to the list as it
  // is when the read finishes, not as it was when the handler closed over it;
  // two fast picks otherwise lose the first file.
  const attachmentsRef = useRef<DraftAttachment[]>([]);
  // Steering is a different verb with a different failure mode (409 when the
  // turn ended meanwhile), so it is only offered when the surface can do it.
  const steering = running && onSteer !== undefined;
  const blocked = disabled || sending;

  useEffect(() => onAskRequested((ask) => {
    const snippet = snippetFor(ask);
    // 追加而不是替换：用户可能已经写了一半问题，选一段代码是要补材料，不是
    // 要清空重来。前一段末尾的空白先去掉，否则两条引用之间会有空行堆积。
    setDraft((previous) => (previous.trim() === '' ? snippet : `${previous.replace(/\s+$/, '')}\n\n${snippet}`));
    window.setTimeout(() => {
      const box = area.current;
      if (box === null) return;
      box.focus();
      box.setSelectionRange(box.value.length, box.value.length);
    }, 0);
  }), []);

  const commitAttachments = (next: DraftAttachment[]): void => {
    attachmentsRef.current = next;
    setAttachments(next);
  };

  const pick = async (event: ChangeEvent<HTMLInputElement>): Promise<void> => {
    const input = event.currentTarget;
    const picked = Array.from(input.files ?? []);
    // Clearing the input is what lets the same file be picked twice: a file
    // input only fires `change` when its value differs from the last one.
    input.value = '';
    setReading(true);
    try {
      const result = await addFiles(picked, attachmentsRef.current);
      if (result.added.length > 0) {
        commitAttachments([...attachmentsRef.current, ...result.added]);
      }
      // Refusals replace, they do not accumulate: the alert describes the pick
      // that just happened, and the next pick (or a successful send) clears it.
      setRefusals(result.refused);
    } finally {
      setReading(false);
    }
  };

  const submit = async (): Promise<void> => {
    if (sendingRef.current || blocked || reading || draft.trim() === '') return;
    // 斜杠命令在附件之前处理：命令没有「附带文件」这回事，先把它挡在门外，
    // 免得一份附件跟着一条不发送的命令被静默丢掉。
    const command = runSlash(draft, plan);
    if (command.handled) {
      setDraft('');
      setPlan((was) => command.plan ?? was);
      setNotice(command.message ?? '');
      return;
    }
    const files = toAttachments(attachmentsRef.current);
    // A steer has no attachments on the wire (SteerRequest carries only text),
    // so steering with a file attached would drop it without a word. Refuse
    // instead: a sentence is recoverable, a lost screenshot is not.
    if (steering && files.length > 0) {
      setRefusals([
        {
          name: null,
          reason:
            '转交时不能附带文件：正在运行的回合只接受文本。等这一回合结束后，再把它作为消息发送。',
        },
      ]);
      return;
    }
    sendingRef.current = true;
    setSending(true);
    try {
      // 引导是往运行中的回合里塞一句话，它没有 plan 这个概念：那一回合的权限
      // 早已按它自己的消息决定了，所以只有新消息才带这个意图。
      const accepted = steering ? await onSteer(draft) : await onSend(draft, files, plan);
      if (accepted) {
        // Cleared on acceptance only. A failed send keeps the text and the
        // files: the store reports the failure in its own banner, and a file
        // the user picked from disk cannot be recovered by retyping.
        setDraft('');
        commitAttachments([]);
        setRefusals([]);
      }
    } catch {
      // A handler that throws instead of resolving false is a bug in the
      // caller, but swallowing it here keeps the composer usable and the draft
      // intact; the surface that owns the error banner reports the failure.
    } finally {
      sendingRef.current = false;
      setSending(false);
    }
  };

  const stop = async (): Promise<void> => {
    if (onStop === undefined || stoppingRef.current) return;
    stoppingRef.current = true;
    setStopping(true);
    try {
      await onStop();
    } catch {
      // Same reasoning as submit(): the button must come back.
    } finally {
      stoppingRef.current = false;
      setStopping(false);
    }
  };

  // 占位文字只说「这是什么」，快捷键全文进 title 与工具条小字：占位文字在
  // 窄输入框里会折行，折行的占位文字比没有占位文字更难读。前缀「给代理发
  // 消息」「引导正在运行的回合」被 SessionView.test.tsx 钉住，不能改。
  const placeholder = disabled
    ? (disabledReason ?? '代理正在运行…')
    : steering
      ? '引导正在运行的回合'
      : '给代理发消息';
  const keyboardHint = steering
    ? 'Enter 在步骤之间插入引导'
    : 'Enter 发送，Shift+Enter 换行';

  return (
    <form
      className="composer"
      onSubmit={(event) => {
        event.preventDefault();
        void submit();
      }}
    >
      {refusals.length > 0 && (
        <div className="composer-strip composer-refusals" role="alert">
          <ul className="composer-strip">
            {refusals.map((refusal, index) => (
              // A refusal has no id of its own and two files may share a name,
              // so the index is the only stable part of the key here.
              <li key={`${refusal.name ?? 'selection'}-${String(index)}`}>{refusal.reason}</li>
            ))}
          </ul>
          <button
            type="button"
            className="link-button"
            onClick={() => {
              setRefusals([]);
            }}
          >
            关闭
          </button>
        </div>
      )}

      {attachments.length > 0 && (
        <ul className="composer-strip composer-attachments">
          {attachments.map((attachment) => (
            <li key={attachment.id} className="composer-attachment">
              <span className="mono composer-attachment-name" title={attachment.name}>
                {attachment.name}
              </span>{' '}
              <span className="muted">
                {attachment.kind} · {formatBytes(attachment.bytes)}
              </span>{' '}
              <button
                type="button"
                className="link-button"
                aria-label={`移除 ${attachment.name}`}
                disabled={blocked}
                onClick={() => {
                  commitAttachments(removeAttachment(attachmentsRef.current, attachment.id));
                }}
              >
                移除
              </button>
            </li>
          ))}
        </ul>
      )}

      <textarea
        className="composer-input"
        ref={area}
        value={draft}
        rows={2}
        placeholder={placeholder}
        title={keyboardHint}
        disabled={blocked}
        onChange={(event) => {
          setDraft(event.target.value);
          setNotice('');
        }}
        onKeyDown={(event) => {
          if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) {
            event.preventDefault();
            void submit();
          }
        }}
      />
      {/* 工具条独占输入框下面一行：附件在左、停止与发送在右。窄屏时这一行
          自己换行（见 styles/composer.css），输入框不参与挤压。 */}
      <div className="composer-toolbar">
        <div className="composer-toolbar-side composer-toolbar-left">
          {/* A real file input, not a hidden one behind a styled label: a
              display:none input cannot be tabbed to, and a mouse-only affordance
              is the one thing a keyboard user cannot work around. It stays in
              the tab order and opens with Enter/Space on its own. */}
          <input
            className="composer-attach"
            type="file"
            multiple
            accept="image/*,.diff,.patch"
            aria-label="添加图片或 .diff/.patch 文件"
            title={PICKER_HINT}
            disabled={blocked || reading}
            onChange={(event) => {
              void pick(event);
            }}
          />
          <button
            type="button"
            className="composer-plan"
            aria-pressed={plan}
            title="这一回合只看不改：只提供读取、搜索与抓取，写文件与跑命令会被拒绝"
            disabled={blocked || steering}
            onClick={() => {
              setPlan((was) => !was);
            }}
          >
            {plan ? '计划模式：开' : '计划模式'}
          </button>
          <span className="composer-hint" role="status">
            {notice === '' ? keyboardHint : notice}
          </span>
        </div>
        <div className="composer-toolbar-side composer-toolbar-right">
          {running && onStop !== undefined && (
            <button
              type="button"
              className="button button-ghost composer-stop"
              disabled={stopping}
              onClick={() => {
                void stop();
              }}
            >
              {stopping ? '正在停止…' : '停止'}
            </button>
          )}
          <button type="submit" className="button button-primary" disabled={blocked || draft.trim() === ''}>
            {sending ? '正在发送…' : steering ? '引导' : '发送'}
          </button>
        </div>
      </div>
    </form>
  );
}