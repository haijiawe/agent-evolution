// Message composer. Enter sends, Shift+Enter is a newline.
//
// 版式是整宽卡片、上下两段：输入区独占一行，工具条（附件在左、发送在右）在
// 下面一行。旧版式把三者排在同一行，右栏开着、中列约 480px 时输入框被挤到
// 约 190px——输入是这张卡片的主角，任何宽度下都不许给它让位。覆盖样式在
// styles/chat/composer.css（styles.css 是共享文件，不动）。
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
//
// The decisions themselves — draft, files, plan, slash commands, the two
// re-entrancy guards, submit/stop — live in state/composer/composerDraft.ts so the Morrow
// shell draws the same composer without a second copy of the send path. This
// file keeps the DOM: the picker, the caret and every ref to an element.
import { useEffect, useRef } from 'react';
import type { ChangeEvent, ReactNode } from 'react';
import type { OutgoingAttachment } from '../../api/core/client';
import {
  formatBytes,
  MAX_ATTACHMENT_BYTES,
  MAX_ATTACHMENTS,
  type DraftAttachment,
} from '../../state/composer/attachments';
import { onAskRequested, snippetFor } from '../../state/composer/ask';
import { isSubmitKey, useComposerDraft } from '../../state/composer/composerDraft';
import type { SlashCommand } from '../../state/composer/slash';
import { t as ui } from '../../i18n';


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
  /** Resolves true when the next message was accepted into the local queue. */
  onQueue?: (text: string, attachments: OutgoingAttachment[], plan: boolean) => Promise<boolean>;
  /** Ask the running turn to stop; absent hides the Stop button. */
  onStop?: () => Promise<boolean>;
  /**
   * Record a recognized slash command in the session log. The command still
   * applies locally; the callback only makes the act durable first, so a
   * rejected record leaves the draft and the plan flag untouched.
   */
  onCommand?: (command: SlashCommand) => Promise<boolean>;
  /**
   * Rendered at the start of the control row. The app shell puts the live model
   * picker here; tests that do not care pass nothing and the row is unchanged.
   */
  modelSlot?: ReactNode;
}

export function Composer({
  disabled,
  disabledReason,
  onSend,
  running = false,
  onSteer,
  onQueue,
  onStop,
  onCommand,
  modelSlot,
}: ComposerProps) {
  const pickerHint = ui('dyn.765a2fe3dc', {
    v1: formatBytes(MAX_ATTACHMENT_BYTES),
    v2: String(MAX_ATTACHMENTS),
  });
  const {
    draft,
    setDraft,
    changeDraft,
    attachments,
    remove,
    refusals,
    dismissRefusals,
    reading,
    addPicked,
    plan,
    togglePlan,
    notice,
    sending,
    stopping,
    steering,
    queueing,
    blocked,
    submit,
    stop,
  } = useComposerDraft({
    disabled,
    running,
    onSend,
    onSteer,
    onQueue,
    onStop,
    onCommand,
  });
  // 编辑器把选区交过来时要聚焦到这里，并把光标放到末尾：那段代码是问题前面的
  // 引用，光标必须落在它后面，否则用户一敲字就把引用切断了。
  const area = useRef<HTMLTextAreaElement | null>(null);
  const fileInput = useRef<HTMLInputElement | null>(null);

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
  }), [setDraft]);

  const pick = async (event: ChangeEvent<HTMLInputElement>): Promise<void> => {
    const input = event.currentTarget;
    const picked = Array.from(input.files ?? []);
    // Clearing the input is what lets the same file be picked twice: a file
    // input only fires `change` when its value differs from the last one.
    input.value = '';
    await addPicked(picked);
  };

  // 占位文字只说「这是什么」，快捷键全文进 title 与工具条小字：占位文字在
  // 窄输入框里会折行，折行的占位文字比没有占位文字更难读。前缀「给代理发
  // 消息」「引导正在运行的回合」被 SessionView.test.tsx 钉住，不能改。
  const placeholder = disabled
    ? (disabledReason ?? ui("dyn.4f5f7a9371"))
    : queueing
      ? ui('composer.queuePlaceholder')
      : steering
        ? ui("dyn.af60920d5e")
        : ui("dyn.7390ca76c6");
  const keyboardHint = queueing
    ? ui('composer.queueHint')
    : steering
      ? ui("dyn.c959c97b18")
      : ui("dyn.0e9125bbfb");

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
            onClick={dismissRefusals}
          >{ui('ui.6c14bd7f6f')}</button>
        </div>
      )}

      {attachments.length > 0 && (
        <ul className="composer-strip composer-attachments">
          {attachments.map((attachment: DraftAttachment) => (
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
                aria-label={ui("dyn.8123d266bf", { v1: attachment.name })}
                disabled={blocked}
                onClick={() => {
                  remove(attachment.id);
                }}
              >{ui('ui.2f752c005e')}</button>
            </li>
          ))}
        </ul>
      )}

      <textarea
        className="composer-input"
        aria-label={placeholder}
        ref={area}
        value={draft}
        rows={2}
        placeholder={placeholder}
        title={keyboardHint}
        disabled={blocked}
        onChange={(event) => {
          changeDraft(event.target.value);
        }}
        onKeyDown={(event) => {
          if (isSubmitKey(event)) {
            event.preventDefault();
            void submit();
          }
        }}
      />
      {/* 工具条独占输入框下面一行：附件在左、停止与发送在右。窄屏时这一行
          自己换行（见 styles/chat/composer.css），输入框不参与挤压。 */}
      <div className="composer-toolbar">
        <div className="composer-toolbar-side composer-toolbar-left">
          {modelSlot}
          {/* The picker stays a real file input, but the visible affordance is a
              button: the native control's "Choose file / No file chosen" labels
              follow the browser's language, not this app's locale. The button
              keeps the tab stop and opens the input programmatically. */}
          <input
            ref={fileInput}
            className="composer-attach-input"
            type="file"
            multiple
            accept="image/*,audio/*,video/*,.diff,.patch,.wav,.mp3,.m4a,.flac,.ogg,.mp4,.mov,.webm"
            aria-label={ui('ui.02dd86fac6')}
            title={pickerHint}
            tabIndex={-1}
            disabled={blocked || reading}
            onChange={(event) => {
              void pick(event);
            }}
          />
          <button
            type="button"
            className="composer-attach"
            title={pickerHint}
            disabled={blocked || reading}
            onClick={() => {
              fileInput.current?.click();
            }}
          >
            {ui('composer.attach')}
          </button>
          <button
            type="button"
            className="composer-plan"
            aria-pressed={plan}
            title={ui('ui.067ff24200')}
            disabled={blocked || steering}
            onClick={togglePlan}
          >
            {plan ? ui("dyn.274a5d29aa") : ui("dyn.73ebb54e92")}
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
              {stopping ? ui("dyn.a6dd18c3f2") : ui("dyn.a17f70a8d3")}
            </button>
          )}
          <button type="submit" className="button button-primary" disabled={blocked || draft.trim() === ''}>
            {sending
              ? ui("dyn.a822c08742")
              : queueing
                ? ui('composer.queueAction')
                : steering
                  ? ui("dyn.e3b92fe972")
                  : ui("dyn.1214d633a4")}
          </button>
        </div>
      </div>
    </form>
  );
}
