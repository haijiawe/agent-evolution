// Derived from youyuwangzi0001/Morrow@1cc508d (MIT). See ../LICENSE.
//
// 交付清单（Morrow 的 activity.tsx 里「成品」那一节）：模型用 present 工具交给
// 操作者的文件。数据来自 GET /api/delivery/presents.ts，读的是 <dataDir>/presented.jsonl。
//
// 两条规矩：
//   1. 空清单不是错误：没交过文件是一个事实，画一个空壳比不画更糟。
//   2. 文件大小是**交出去那一刻**的记录，不是现在的大小。所以这里不做「打开」
//      按钮——预览里没有文件读取能力，做了就是点了没反应。
import type { JSX } from 'react';
import type { MorrowPresent } from '../shared/types';
import { t as ui } from '../../i18n';

export interface MorrowPresentsProps {
  presents: readonly MorrowPresent[];
  onClose: () => void;
}

function formatBytes(bytes: number): string {
  if (bytes <= 0) return '—';
  if (bytes < 1024) return String(bytes) + ' B';
  if (bytes < 1024 * 1024) return (bytes / 1024).toFixed(1) + ' KB';
  return (bytes / (1024 * 1024)).toFixed(1) + ' MB';
}

function formatWhen(ts: number): string {
  if (ts <= 0) return ui('morrow.presents.noTimestamp');
  const date = new Date(ts);
  const pad = (n: number): string => String(n).padStart(2, '0');
  return String(date.getFullYear()) + '-' + pad(date.getMonth() + 1) + '-' + pad(date.getDate()) + ' ' + pad(date.getHours()) + ':' + pad(date.getMinutes());
}

/** 只取最后一段：整条绝对路径在 360px 会占掉三行。 */
function baseName(path: string): string {
  const parts = path.split(/[\\/]/).filter((part) => part !== '');
  return parts[parts.length - 1] ?? path;
}

export function MorrowPresents({ presents, onClose }: MorrowPresentsProps): JSX.Element {
  return (
    <section className="mo-canvas-track" aria-label={ui('morrow.presents.aria')}>
      <header className="mo-canvas-head">
        <span className="mo-canvas-title mo-truncate">{ui('morrow.presents.title')}</span>
        <span className="mo-spacer" />
        <button
          type="button"
          className="mo-canvas-close"
          onClick={onClose}
          title={ui('morrow.presents.collapse')}
        >
          {ui('morrow.presents.collapse')}
        </button>
      </header>
      <div className="mo-canvas-body">
        {presents.length === 0 ? (
          <div className="mo-canvas-empty">
            <p className="mo-canvas-empty-title">{ui('morrow.presents.emptyTitle')}</p>
            <p className="mo-canvas-empty-hint">{ui('morrow.presents.emptyHint')}</p>
          </div>
        ) : (
          <ul className="mo-present-list">
            {presents.map((item) => (
              <li key={item.path + String(item.ts)} className="mo-present">
                <span className="mo-present-name mo-truncate" title={item.path}>
                  {baseName(item.path)}
                </span>
                <span className="mo-present-size mo-mono">{formatBytes(item.size)}</span>
                <span className="mo-present-when mo-mono">{formatWhen(item.ts)}</span>
                {item.description === '' ? null : (
                  <span className="mo-present-note mo-truncate">{item.description}</span>
                )}
              </li>
            ))}
          </ul>
        )}
      </div>
    </section>
  );
}
