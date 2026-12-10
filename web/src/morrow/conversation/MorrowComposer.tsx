// Derived from youyuwangzi0001/Morrow@1cc508d (MIT). See ../LICENSE.
//
// 输入区外壳（Wave 4）：受控组件，只收 value/onChange/onSend/onStop。
// Morrow 的 composer 有 53 处 store、4 处 IPC，照搬会把发送逻辑写两遍，所以这里
// 只做视觉外壳：状态与发送规则来自 state/composer/composerDraft.ts 的同一个 hook，
// Agent Evolution 的 Composer 用的是它，这里不再抄一遍（Enter 发送、Shift+Enter 换行，
// 重入闸、只受理才清空，都是那份实现的一部分）。
//
// 草稿仍由外壳持有（MorrowShell 传 value/onChange），所以 hook 走受控形态：
// value 传进去，改动通过 onValueChange 回到外壳。
//
// 附件入口第一版不渲染：没有接通的东西不做成「点了没反应」的按钮。
import { useRef, useState } from 'react';
import type { ChangeEvent, JSX } from 'react';
import type { OutgoingAttachment } from '../../api/core/client';
import { formatBytes, MAX_ATTACHMENT_BYTES, MAX_ATTACHMENTS } from '../../state/composer/attachments';
import { isSubmitKey, useComposerDraft } from '../../state/composer/composerDraft';
import { t as ui } from '../../i18n';
import { MorrowModelPicker } from './MorrowModelPicker';
import type { ProviderCatalog } from '../../api/providers/models';
import type { ModelSwitchReply, ProviderEffortReply } from '../../api/providers/providers';

export interface MorrowComposerProps {
  value: string;
  onChange: (next: string) => void;
  /** 只送文本；宿主之外的预览仍走这条。 */
  onSend: (text: string) => Promise<boolean>;
  /**
   * 宿主输入区的完整发送路径。给了它，附件与计划位才跟着这条消息走；
   * 没给时附件入口不渲染，避免出现「选了文件却没送出去」的假按钮。
   */
  onSendRich?: (
    text: string,
    attachments: readonly OutgoingAttachment[],
    plan: boolean,
  ) => Promise<boolean>;
  /** 运行中才有停止；没有回调就不画停止按钮。 */
  onStop?: () => Promise<boolean>;
  /** Host only: live catalogue for the model picker. Omitted in preview. */
  onLoadModels?: () => Promise<ProviderCatalog>;
  /** Host only: switch the running process's model without a restart. */
  onSelectModel?: (model: string) => Promise<ModelSwitchReply>;
  /** Reasoning level in force; empty means the provider's own default. */
  effort?: string;
  /** Whether the running line's wire carries the field at all. */
  effortSupported?: boolean;
  /** Host only: change the level for the next turn. */
  onSelectEffort?: (level: string) => Promise<ProviderEffortReply>;
  disabled: boolean;
  running: boolean;
  model: string;
  /** 运行模式（模型给，不读 store）。 */
  mode: string;
  /** 审批方式（模型给，不读 store）。 */
  permission: string;
}

export function MorrowComposer({
  value,
  onChange,
  onSend,
  onSendRich,
  onStop,
  onLoadModels,
  onSelectModel,
  effort = '',
  effortSupported = false,
  onSelectEffort,
  disabled,
  running,
  model,
  mode,
  permission,
}: MorrowComposerProps): JSX.Element {
  // slash 与 plan 由 hook 负责（它在 submit() 里先跑 runSlash，命令根本到不了
  // onSend），所以这里不另写一套 —— 原来我在 onSend 里再做一次，那段是死代码。
  const {
    draft,
    changeDraft,
    attachments,
    remove,
    refusals,
    dismissRefusals,
    reading,
    addPicked,
    plan,
    togglePlan,
    sending,
    stopping,
    steering,
    blocked,
    notice,
    submit,
    stop,
  } =
    useComposerDraft({
    disabled,
    running,
    value,
    onValueChange: onChange,
    // 宿主给了完整签名时，附件和计划位跟着消息走；预览只送一句话，保持旧行为。
    onSend: (text, files, planMode) =>
      onSendRich === undefined ? onSend(text) : onSendRich(text, files, planMode),
    onStop,
  });
  const fileInput = useRef<HTMLInputElement | null>(null);
  const pickerHint = ui('dyn.765a2fe3dc', {
    v1: formatBytes(MAX_ATTACHMENT_BYTES),
    v2: String(MAX_ATTACHMENTS),
  });
  const canAttach = onSendRich !== undefined;
  const empty = draft.trim() === '';
  const inputLabel = disabled
    ? ui('morrow.composer.waiting')
    : steering
      ? ui('morrow.composer.steer')
      : ui('morrow.composer.message');
  const modeText =
    mode === '默认' ? ui('morrow.composer.mode.default') : mode === '计划' ? ui('morrow.composer.mode.plan') : mode;
  const permissionText = permission === '每次询问' ? ui('morrow.composer.permission.ask') : permission;
  // The same four levels the settings pane offers. A level the report saved but
  // this list does not know stays visible instead of silently snapping back.
  const effortLevels = ['minimal', 'low', 'medium', 'high'];
  const effortOptions =
    effort !== '' && !effortLevels.includes(effort) ? [effort, ...effortLevels] : effortLevels;
  const effortLabel = (level: string): string => {
    const key = `settings.provider.defaults.effort.${level}`;
    const text = ui(key);
    return text === key ? level : text;
  };
  const [effortBusy, setEffortBusy] = useState(false);
  const [effortError, setEffortError] = useState('');
  const chooseEffort = (level: string): void => {
    if (onSelectEffort === undefined || level === effort) return;
    setEffortBusy(true);
    setEffortError('');
    onSelectEffort(level)
      .catch((failure: unknown) => {
        // The select still shows the old level because the parent owns it; the
        // sentence says why nothing moved.
        setEffortError(failure instanceof Error ? failure.message : String(failure));
      })
      .finally(() => setEffortBusy(false));
  };

  return (
    <form
      className="composer-shell"
      onSubmit={(event) => {
        event.preventDefault();
        void submit();
      }}
    >
      {refusals.length > 0 ? (
        <div className="mo-composer-strip mo-composer-refusals" role="alert">
          <ul>
            {refusals.map((refusal, index) => (
              <li key={`${refusal.name ?? 'selection'}-${String(index)}`}>{refusal.reason}</li>
            ))}
          </ul>
          <button type="button" className="mo-composer-strip-close" onClick={dismissRefusals}>
            {ui('ui.6c14bd7f6f')}
          </button>
        </div>
      ) : null}
      {attachments.length > 0 ? (
        <ul className="mo-composer-strip mo-composer-files" aria-label={pickerHint}>
          {attachments.map((attachment) => (
            <li key={attachment.id} className="mo-composer-file">
              <span className="mo-mono mo-truncate" title={attachment.name}>{attachment.name}</span>
              <span className="mo-composer-file-meta">
                {attachment.kind} · {formatBytes(attachment.bytes)}
              </span>
              <button
                type="button"
                className="mo-composer-file-remove"
                aria-label={ui('dyn.8123d266bf', { v1: attachment.name })}
                disabled={blocked}
                onClick={() => remove(attachment.id)}
              >
                ×
              </button>
            </li>
          ))}
        </ul>
      ) : null}
      <input
        ref={fileInput}
        type="file"
        multiple
        hidden
        onChange={(event: ChangeEvent<HTMLInputElement>) => {
          const input = event.currentTarget;
          const picked = Array.from(input.files ?? []);
          // 清空 value 才能再次选同一个文件；文件 input 只在新值不同时触发 change。
          input.value = '';
          void addPicked(picked);
        }}
      />
      <textarea
        className="composer-input"
        rows={2}
        value={draft}
        disabled={blocked}
        aria-label={inputLabel}
        placeholder={inputLabel}
        onChange={(event) => changeDraft(event.target.value)}
        onKeyDown={(event) => {
          if (isSubmitKey(event)) {
            event.preventDefault();
            void submit();
          }
        }}
      />
      <div className="composer-toolbar">
        {onLoadModels !== undefined && onSelectModel !== undefined ? (
          <MorrowModelPicker
            model={model}
            disabled={disabled || running}
            onLoad={onLoadModels}
            onSelect={onSelectModel}
          />
        ) : (
          <span className="composer-model mo-mono">{model}</span>
        )}
        {onSelectEffort !== undefined && effortSupported ? (
          <label className="composer-chip mo-composer-effort" title={ui('morrow.composer.effortHint')}>
            <span className="mo-composer-effort-label" aria-hidden="true">
              {ui('morrow.composer.effortShort')}
            </span>
            <select
              data-testid="composer-effort"
              aria-label={ui('morrow.composer.effort')}
              value={effort}
              disabled={disabled || running || effortBusy}
              onChange={(event) => chooseEffort(event.target.value)}
            >
              <option value="">{ui('morrow.composer.effortDefault')}</option>
              {effortOptions.map((level) => (
                <option value={level} key={level}>
                  {effortLabel(level)}
                </option>
              ))}
            </select>
          </label>
        ) : null}
        {/* 模式与权限：Morrow 的输入区左边有一组 chip，值是 store 里的 plan 与
            permission。这里两个值都由模型给（mode/permission），不读任何 store；
            它们是纯展示，不是可点的下拉——预览里没有切换器可点，做下拉就是死按钮。
            宿主给了 onSendRich 时，计划位可以真的切换；attachment 入口也只在这时出现。 */}
        <span className="composer-chip mo-composer-mode mo-mono" title={ui('morrow.composer.mode')}>
          {modeText}
        </span>
        {canAttach ? (
          <>
            <button
              type="button"
              className={'composer-chip mo-composer-action' + (plan ? ' is-on' : '')}
              aria-pressed={plan}
              title={ui('morrow.composer.plan')}
              onClick={togglePlan}
            >
              {plan ? ui('morrow.composer.planOn') : ui('morrow.composer.plan')}
            </button>
            <button
              type="button"
              className="composer-chip mo-composer-action"
              title={pickerHint}
              disabled={blocked || reading}
              onClick={() => fileInput.current?.click()}
            >
              {reading ? ui('morrow.composer.reading') : ui('morrow.composer.attach')}
            </button>
          </>
        ) : null}
        <span className="composer-chip composer-chip-quiet mo-mono" title={ui('morrow.composer.permission')}>
          {permissionText}
        </span>
        <span className="mo-spacer" />
        {running && onStop !== undefined ? (
          <button
            type="button"
            className="mo-btn mo-btn-stop"
            disabled={stopping}
            onClick={() => {
              void stop();
            }}
          >
            {stopping ? ui('morrow.composer.stopping') : ui('morrow.composer.stop')}
          </button>
        ) : null}
        <button type="submit" className="mo-btn mo-btn-send" disabled={blocked || empty}>
          {sending
            ? ui('morrow.composer.sending')
            : steering
              ? ui('morrow.composer.steer')
              : plan
                ? ui('morrow.composer.plan')
                : ui('morrow.composer.send')}
        </button>
      </div>
      {effortError === '' ? null : (
        <p className="composer-notice mo-mono" role="alert">
          {ui('morrow.composer.effortFailed')}
          {effortError}
        </p>
      )}
      {notice === '' ? null : (
        <p className="composer-notice mo-mono" role="status">
          {notice}
        </p>
      )}
    </form>
  );
}
