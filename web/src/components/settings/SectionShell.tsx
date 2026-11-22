// 设置的每一节共用同一个外壳：一块 h2 + 一份说明 + 内容。
//
// 为什么抽出这个而不是到处复制 <section>：左栏导航会滚动定位到每个 h2 的 id，
// id 只在这个文件里生成一次，就等于全页只有一处能把它写错。同时它给每节统一的
// aria-labelledby，读屏把 h2 念成这一组的名字，而不是一个孤零零的标题。
import type { ReactNode } from 'react';

export interface SectionShellProps {
  /** 锚点 id，左栏导航用它滚动定位，全页唯一。 */
  id: string;
  title: string;
  /** 这一节要交代的一句话；说明比标题长是对的。 */
  lead?: string;
  children: ReactNode;
}

export function SectionShell({ id, title, lead, children }: SectionShellProps) {
  const headingId = `settings-${id}-title`;
  return (
    <section className="settings-section" id={`settings-${id}`} data-section={id} aria-labelledby={headingId}>
      <h2 id={headingId}>{title}</h2>
      {lead === undefined ? null : <p className="settings-section-lead">{lead}</p>}
      {children}
    </section>
  );
}
