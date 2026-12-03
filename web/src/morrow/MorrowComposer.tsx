// Derived from youyuwangzi0001/Morrow@1cc508d (MIT). See ./LICENSE.
//
// 输入区外壳（Wave 4）：受控组件，只收 value/onChange/onSend/onStop。
// Morrow 的 composer 有 53 处 store、4 处 IPC，照搬会把发送逻辑写两遍，所以这里
// 只做视觉外壳：状态与发送规则来自 state/composerDraft.ts 的同一个 hook，
// Hearth 的 Composer 用的是它，这里不再抄一遍（Enter 发送、Shift+Enter 换行，
// 重入闸、只受理才清空，都是那份实现的一部分）。
//
// 草稿仍由外壳持有（MorrowShell 传 value/onChange），所以 hook 走受控形态：
// value 传进去，改动通过 onValueChange 回到外壳。
//
// 附件入口第一版不渲染：没有接通的东西不做成「点了没反应」的按钮。
import type { JSX } from 'react';
import { isSubmitKey, useComposerDraft } from '../state/composerDraft';

export interface MorrowComposerProps {
  value: string;
  onChange: (next: string) => void;
  /** 解析为 true 表示已受理；只有那时草稿才清空。 */
  onSend: (text: string) => Promise<boolean>;
  /** 运行中才有停止；没有回调就不画停止按钮。 */
  onStop?: () => Promise<boolean>;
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
  onStop,
  disabled,
  running,
  model,
  mode,
  permission,
}: MorrowComposerProps): JSX.Element {
  // slash 与 plan 由 hook 负责（它在 submit() 里先跑 runSlash，命令根本到不了
  // onSend），所以这里不另写一套 —— 原来我在 onSend 里再做一次，那段是死代码。
  const { draft, changeDraft, sending, stopping, steering, blocked, plan, notice, submit, stop } =
    useComposerDraft({
    disabled,
    running,
    value,
    onValueChange: onChange,
    // 这个外壳只送一句话：附件列表和计划模式是 Hearth composer 的概念，
    // Morrow 的动作签名里没有它们，所以按空列表、plan=false 交给它。
    onSend: (text) => onSend(text),
    onStop,
  });
  const empty = draft.trim() === '';

  return (
    <form
      className="composer-shell"
      onSubmit={(event) => {
        event.preventDefault();
        void submit();
      }}
    >
      <textarea
        className="composer-input"
        rows={2}
        value={draft}
        disabled={blocked}
        aria-label={disabled ? '等待审批，暂时不能输入' : steering ? '引导正在运行的回合' : '给代理发消息'}
        placeholder={disabled ? '等待审批，暂时不能输入' : steering ? '引导正在运行的回合' : '给代理发消息'}
        onChange={(event) => changeDraft(event.target.value)}
        onKeyDown={(event) => {
          if (isSubmitKey(event)) {
            event.preventDefault();
            void submit();
          }
        }}
      />
      <div className="composer-toolbar">
        <span className="composer-model mo-mono">{model}</span>
        {/* 模式与权限：Morrow 的输入区左边有一组 chip，值是 store 里的 plan 与
            permission。这里两个值都由模型给（mode/permission），不读任何 store；
            它们是纯展示，不是可点的下拉——预览里没有切换器可点，做下拉就是死按钮。 */}
        <span className="composer-chip mo-mono" title="本轮的运行模式">
          {mode}
        </span>
        <span className="composer-chip composer-chip-quiet mo-mono" title="工具的审批方式">
          {permission}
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
            {stopping ? '停止中' : '停止'}
          </button>
        ) : null}
        <button type="submit" className="mo-btn mo-btn-send" disabled={blocked || empty}>
          {sending ? '发送中' : steering ? '引导' : plan ? '计划' : '发送'}
        </button>
      </div>
      {notice === '' ? null : (
        <p className="composer-notice mo-mono" role="status">
          {notice}
        </p>
      )}
    </form>
  );
}
