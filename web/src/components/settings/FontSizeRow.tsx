// 一个字号角色的一行：滑杆 + 数字框 + 当前值 + 默认值 + 恢复默认。
//
// 为什么滑杆和数字框两个都在：滑杆是「试着看」，数字框是「就要 15」。数字框在输入
// 途中可能是空串或少一位数字，这里回落到当前值再交给 store，不能让一次回车把
// 字号改成 NaN——store 自己也会夹紧，但界面不该先跳一下再被拉回来。
import { FONT_SIZE_MAX, FONT_SIZE_MIN } from '../../state/preferences/theme';
import { t as ui } from '../../i18n';


export interface FontSizeRowProps {
  /** 角色键，用作 data-testid 与 label 的绑定名。 */
  role: 'text' | 'code' | 'terminal';
  label: string;
  /** 这个角色干嘛用的，例如「对话正文与输入框」。 */
  hint: string;
  /** 试排的字样，让读者在改之前先看见效果。 */
  sample: string;
  value: number;
  defaultValue: number;
  onChange: (px: number) => void;
  onReset: () => void;
}

export function FontSizeRow({ role, label, hint, sample, value, defaultValue, onChange, onReset }: FontSizeRowProps) {
  const id = `settings-font-${role}`;
  const parse = (raw: string): number | null => {
    const next = Number(raw);
    if (raw.trim() === '' || !Number.isFinite(next)) return null;
    return Math.min(FONT_SIZE_MAX, Math.max(FONT_SIZE_MIN, Math.round(next)));
  };
  return (
    <div className="settings-font-row" data-testid={`font-row-${role}`}>
      <div>
        <div className="settings-font-head">
          <label className="settings-font-name" htmlFor={id}>
            {label}
          </label>
          <span className="settings-font-sample" data-role={role} aria-hidden="true">
            {sample}
          </span>
        </div>
        <p className="settings-note">{ui('ui.ed845b6a32')}{hint}{ui('settings.font.currentBefore')}<strong data-testid={`font-value-${role}`}>{value}</strong>{ui('settings.font.currentAfter', { defaultValue })}</p>
      </div>
      <div className="settings-font-controls">
        <input
          className="settings-font-slider"
          type="range"
          aria-label={ui("dyn.127aa1ed5b", { v1: label })}
          min={FONT_SIZE_MIN}
          max={FONT_SIZE_MAX}
          step={1}
          value={value}
          data-testid={`font-slider-${role}`}
          onChange={(event) => {
            const next = parse(event.currentTarget.value);
            if (next !== null) onChange(next);
          }}
        />
        <input
          id={id}
          className="settings-input"
          type="number"
          min={FONT_SIZE_MIN}
          max={FONT_SIZE_MAX}
          step={1}
          value={value}
          aria-describedby={undefined}
          data-testid={`font-${role}`}
          title={`${FONT_SIZE_MIN}–${FONT_SIZE_MAX}px`}
          onChange={(event) => {
            const next = parse(event.currentTarget.value);
            if (next !== null) onChange(next);
          }}
        />
        <span className="muted">px</span>
        <button
          type="button"
          className="button button-ghost"
          data-testid={`font-reset-${role}`}
          disabled={value === defaultValue}
          onClick={onReset}
        >{ui('ui.a191935bc6')}</button>
      </div>
    </div>
  );
}
