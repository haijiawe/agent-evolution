// 一张可选卡：过程可见性、主题、工作台清单都用同一种形状。
//
// 用 role="radio" 而不是 <select>：三档差别在「到底显示什么」，那是一段要读的
// 文字，塞进下拉框就只能看见当前一档。aria-checked 是读屏唯一认得的选中信号，
// 所以高亮样式也从它来（见 settings.css）。
import type { ReactNode } from 'react';

export interface ChoiceCardProps {
  title: string;
  /** 这一张到底做什么；写给读者，不是写给实现。 */
  body: string;
  /** 当前是否选中。 */
  checked: boolean;
  /** 点了之后做什么。 */
  onChoose: () => void;
  /** 标题旁的小标（例如「默认」）。 */
  badge?: ReactNode;
  testId?: string;
}

export function ChoiceCard({ title, body, checked, onChoose, badge, testId }: ChoiceCardProps) {
  return (
    <button
      type="button"
      role="radio"
      aria-checked={checked}
      className="settings-card settings-card-select"
      data-testid={testId}
      onClick={onChoose}
    >
      <span className="settings-card-title">
        {title}
        {badge === undefined ? null : badge}
      </span>
      <span className="settings-card-text">{body}</span>
    </button>
  );
}
