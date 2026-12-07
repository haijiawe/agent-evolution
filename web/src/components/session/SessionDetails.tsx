// 会话详情页：右栏里的工具 / 子代理 / 交付 / 成本 / 团队。
//
// 这五块以前是对话底部的一张五行卡片。它们说的是「这个会话发生了什么」，
// 不是对话本身；放在正文下面会把输入框一路往下推，窄窗口里还会横向撑开。
// 现在它们只占右栏的一页，页内再用一行小页签分面，纵向不再叠五行。
//
// 访问过的分面保持挂载：交付表单里可能有一半填好的仓库名，成本面板可能刚
// 刷新过。切走再回来不应该把这些清掉。没访问过的分面不挂载，避免打开「工具」
// 就顺手发五个请求。
import { useEffect, useRef, useState } from 'react';
import type { KeyboardEvent as ReactKeyboardEvent, ReactNode } from 'react';
import { t as ui } from '../../i18n';
import '../../styles/shell/session-footer.css';

export type SessionDetailSection = 'tools' | 'subagents' | 'delivery' | 'usage' | 'teams';

const SECTIONS: readonly { key: SessionDetailSection; label: string }[] = [
  { key: 'tools', label: 'ui.a72ef18d9a' },
  { key: 'subagents', label: 'ui.232d2c850c' },
  { key: 'delivery', label: 'ui.presents.tab' },
  { key: 'usage', label: 'ui.sessionCost' },
  { key: 'teams', label: 'ui.21d7042ff0' },
];

export interface SessionDetailsProps {
  section: SessionDetailSection;
  onSection(next: SessionDetailSection): void;
  /** 每个分面的内容；只有访问过的分面会被挂载。 */
  sections: Record<SessionDetailSection, ReactNode>;
}

export function SessionDetails({ section, onSection, sections }: SessionDetailsProps): React.JSX.Element {
  const [visited, setVisited] = useState<ReadonlySet<SessionDetailSection>>(
    () => new Set<SessionDetailSection>([section]),
  );
  const tabRefs = useRef<Array<HTMLButtonElement | null>>([]);

  useEffect(() => {
    setVisited((previous) => (previous.has(section) ? previous : new Set(previous).add(section)));
  }, [section]);

  function move(event: ReactKeyboardEvent<HTMLDivElement>): void {
    const index = SECTIONS.findIndex((entry) => entry.key === section);
    if (index < 0) return;
    let next = index;
    switch (event.key) {
      case 'ArrowRight':
        next = (index + 1) % SECTIONS.length;
        break;
      case 'ArrowLeft':
        next = (index - 1 + SECTIONS.length) % SECTIONS.length;
        break;
      case 'Home':
        next = 0;
        break;
      case 'End':
        next = SECTIONS.length - 1;
        break;
      default:
        return;
    }
    event.preventDefault();
    const target = SECTIONS[next];
    if (target === undefined) return;
    onSection(target.key);
    tabRefs.current[next]?.focus();
  }

  return (
    <div className="session-details session-details-page">
      <div
        className="session-details-nav"
        role="tablist"
        aria-label={ui('ui.sessionDetails.title')}
        onKeyDown={move}
      >
        {SECTIONS.map((entry, index) => {
          const selected = entry.key === section;
          return (
            <button
              key={entry.key}
              type="button"
              role="tab"
              id={`session-details-tab-${entry.key}`}
              className="session-details-tab"
              data-testid={`session-details-tab-${entry.key}`}
              aria-selected={selected}
              aria-controls={
                visited.has(entry.key) ? `session-details-panel-${entry.key}` : undefined
              }
              tabIndex={selected ? 0 : -1}
              ref={(element) => {
                tabRefs.current[index] = element;
              }}
              onClick={() => {
                if (!selected) onSection(entry.key);
              }}
            >
              {ui(entry.label)}
            </button>
          );
        })}
      </div>

      <div className="session-details-panes">
        {SECTIONS.map((entry) => {
          if (!visited.has(entry.key)) return null;
          const active = entry.key === section;
          return (
            <div
              key={entry.key}
              id={`session-details-panel-${entry.key}`}
              className="session-details-pane"
              data-testid={`session-details-panel-${entry.key}`}
              role="tabpanel"
              aria-labelledby={`session-details-tab-${entry.key}`}
              hidden={!active}
              tabIndex={0}
            >
              {sections[entry.key]}
            </div>
          );
        })}
      </div>
    </div>
  );
}
