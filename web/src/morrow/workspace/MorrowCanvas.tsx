// Derived from youyuwangzi0001/Morrow@1cc508d (MIT). See ../LICENSE.
//
// 右画布（Wave 5）：54px 画布头、标签、文档页壳。
// 结构取自 Morrow 的 features/artifacts.tsx，去掉 pdfjs-dist、Office 预览、
// 版本历史与那 7 处 IPC：这一版只渲染文本/HTML 文本，不做脚本执行。
//
// PDF 与 Office 没有接通，所以它们显示明确的「尚未接入」空态，而不是一个
// 看起来能打开、点了什么都不发生的按钮。
import type { JSX } from 'react';
import { t as ui } from '../../i18n';
import { MorrowDocPage } from './MorrowDocPage';
import { MorrowResizeHandle } from '../shell/MorrowResizeHandle';
import type { MorrowCanvasModel } from '../shared/types';

export interface MorrowCanvasProps {
  model: MorrowCanvasModel;
  onClose: () => void;
  /** 拖拽中的宽度（受控）；不传则用 model.width。 */
  width?: number;
  /** 拖拽中回调。 */
  onWidthChange?: (next: number) => void;
  /** 松手后回调（真实路由在这里落盘）。 */
  onWidthCommit?: (next: number) => void;
  /** 双击恢复默认宽度。 */
  onWidthReset?: () => void;
  /** 画布最小/最大宽度，由外壳传入（响应视口）。 */
  minWidth?: number;
  maxWidth?: number;
}

export function MorrowCanvas({
  model,
  onClose,
  width,
  onWidthChange,
  onWidthCommit,
  onWidthReset,
  minWidth = 320,
  maxWidth = 960,
}: MorrowCanvasProps): JSX.Element {
  const doc = model.document;
  const unsupported = doc.kind !== 'text' && doc.kind !== 'markdown';
  const shown = width ?? model.width;
  return (
    <>
      {onWidthChange === undefined ? null : (
        <MorrowResizeHandle
          edge="left"
          value={shown}
          min={minWidth}
          max={maxWidth}
          label={ui('morrow.canvas.resize')}
          onChange={onWidthChange}
          onCommit={onWidthCommit ?? onWidthChange}
          onReset={onWidthReset}
          className="canvas-resizer"
        />
      )}
    <section
      className="mo-canvas-track"
      style={{ width: String(shown) + 'px' }}
      aria-label={ui('morrow.canvas.aria')}
    >
      <header className="mo-canvas-head">
        <span className="mo-canvas-title mo-truncate">{model.title}</span>
        <span className="mo-spacer" />
        <button type="button" className="mo-canvas-close" onClick={onClose} title={ui('morrow.canvas.collapseTitle')}>
          {ui('morrow.canvas.collapse')}
        </button>
      </header>
      <div className="mo-canvas-tabs" role="tablist" aria-label={ui('morrow.canvas.tabs')}>
        {model.tabs.map((tab) => (
          <span
            key={tab.id}
            role="tab"
            aria-selected={tab.active === true}
            className={['mo-canvas-tab', tab.active === true ? 'is-active' : ''].filter(Boolean).join(' ')}
          >
            {tab.label}
          </span>
        ))}
      </div>
      <div className="mo-canvas-body">
        {unsupported ? (
          <div className="mo-canvas-empty">
            <p className="mo-canvas-empty-title">{doc.title}</p>
            <p className="mo-canvas-empty-hint">
              {doc.kind === 'html' ? ui('morrow.canvas.htmlUnsupported') : ui('morrow.canvas.fileUnsupported')}
            </p>
          </div>
        ) : (
          <MorrowDocPage document={doc} />
        )}
      </div>
    </section>
    </>
  );
}
