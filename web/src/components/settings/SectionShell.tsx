// 设置的每一节共用同一个外壳：页头（h2 + 说明）在外，内容在一张卡里。
//
// 页头不放进卡里，是设置中心与普通表单最明显的差别：读者先看见「这一节是什么」，
// 再看见「这一节能改什么」。卡只承担内容，所以每节不会变成一张从头包到尾的
// 大白纸。左栏是真正的 tablist；这一节同时承担 tabpanel 的语义，只有当前选中的
// 节在 DOM 里可见，aria-labelledby 指向自己的 h2。id 仍只在这里生成一次，
// 导航的 aria-controls 和标题的 id 不会各写各的。
//
// 未选中的节只保留外壳，不挂载子组件。这是 DSH 设置外壳的做法：设置页打开时
// 不应该同时发能力、诊断、索引三条读；只有读者真的切到那一节才开始读。
import type { ReactNode } from 'react';

export interface SectionShellProps {
  /** 节的稳定 id；左栏 tab 的 aria-controls 指向它。 */
  id: string;
  title: string;
  /** 这一节要交代的一句话；说明比标题长是对的。 */
  lead?: string;
  /** 当前是否被左栏选中。未选中的节隐藏，子组件也不挂载。 */
  active: boolean;
  children: ReactNode;
}

export function SectionShell({ id, title, lead, active, children }: SectionShellProps) {
  const headingId = `settings-${id}-title`;
  return (
    <section
      className="settings-section"
      id={`settings-${id}`}
      data-section={id}
      aria-labelledby={headingId}
      role="tabpanel"
      tabIndex={active ? 0 : -1}
      hidden={!active}
    >
      <header className="settings-section-head">
        <h2 id={headingId}>{title}</h2>
        {lead === undefined ? null : <p className="settings-section-lead">{lead}</p>}
      </header>
      <div className="settings-section-card">{active ? children : null}</div>
    </section>
  );
}
