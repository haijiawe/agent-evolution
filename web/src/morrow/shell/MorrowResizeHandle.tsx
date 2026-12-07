// Derived from youyuwangzi0001/Morrow@1cc508d (MIT). See ../LICENSE.
//
// 拖拽调宽手柄，搬自 Morrow 的 components.tsx::ResizeHandle（components.css
// 的 .resize-handle / .resize-line 那一节一起搬进了 morrow-shell.css）。
//
// 只搬视觉与交互，不搬它的 store：宽度由外面持有（预览页是本地 state，真实
// 路由由 adapter 决定），所以这里是受控组件——onChange 拖动中回调，onCommit
// 松手回调，onReset 双击恢复默认。
import { useEffect, useRef, useState } from 'react';
import type { JSX, KeyboardEvent as ReactKeyboardEvent, PointerEvent as ReactPointerEvent } from 'react';

export interface MorrowResizeHandleProps {
  value: number;
  min: number;
  max: number;
  /** 手柄在被调整面板的哪条边：right = 面板右缘，left = 面板左缘（右画布）。 */
  edge: 'left' | 'right';
  label: string;
  onChange: (value: number) => void;
  onCommit: (value: number) => void;
  onReset?: () => void;
  className?: string;
}

export function clampWidth(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, Math.round(value)));
}

export function MorrowResizeHandle({
  value,
  min,
  max,
  edge,
  label,
  onChange,
  onCommit,
  onReset,
  className,
}: MorrowResizeHandleProps): JSX.Element {
  const [dragging, setDragging] = useState(false);
  const [hovered, setHovered] = useState(false);
  const start = useRef({ x: 0, value });
  const latest = useRef(value);
  const changeRef = useRef(onChange);
  const commitRef = useRef(onCommit);
  changeRef.current = onChange;
  commitRef.current = onCommit;

  useEffect(() => {
    if (!dragging) return undefined;
    const onMove = (event: PointerEvent): void => {
      const delta = event.clientX - start.current.x;
      const next = clampWidth(edge === 'right' ? start.current.value + delta : start.current.value - delta, min, max);
      latest.current = next;
      changeRef.current(next);
    };
    const finish = (): void => {
      setDragging(false);
      document.body.classList.remove('is-resizing-panel');
      delete document.body.dataset.resizeTarget;
      commitRef.current(latest.current);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', finish, { once: true });
    window.addEventListener('pointercancel', finish, { once: true });
    window.addEventListener('blur', finish, { once: true });
    return () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', finish);
      window.removeEventListener('pointercancel', finish);
      window.removeEventListener('blur', finish);
    };
  }, [dragging, edge, min, max]);

  useEffect(() => {
    if (!dragging) latest.current = value;
  }, [value, dragging]);

  const beginDrag = (event: ReactPointerEvent<HTMLDivElement>): void => {
    if (event.button !== 0) return;
    event.preventDefault();
    start.current = { x: event.clientX, value };
    latest.current = value;
    setDragging(true);
    setHovered(true);
    document.body.classList.add('is-resizing-panel');
    document.body.dataset.resizeTarget = className ?? (edge === 'left' ? 'resize-left' : 'resize-right');
  };

  const onKey = (event: ReactKeyboardEvent<HTMLDivElement>): void => {
    const step = event.shiftKey ? 32 : 16;
    if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
    event.preventDefault();
    const direction = event.key === 'ArrowRight' ? 1 : -1;
    const next = clampWidth(value + (edge === 'right' ? direction : -direction) * step, min, max);
    onChange(next);
    onCommit(next);
  };

  // 读数线的位置：右缘手柄贴着面板右边，左缘手柄贴着面板左边。
  const lineX = edge === 'right' ? value : window.innerWidth - value;

  return (
    <>
      <div
        className={[
          'resize-handle',
          edge === 'left' ? 'is-left' : 'is-right',
          dragging ? 'is-dragging' : '',
          hovered ? 'is-hovered' : '',
          className ?? '',
        ]
          .filter(Boolean)
          .join(' ')}
        role="separator"
        aria-orientation="vertical"
        aria-label={label}
        aria-valuemin={min}
        aria-valuemax={max}
        aria-valuenow={value}
        tabIndex={0}
        onPointerEnter={() => setHovered(true)}
        onPointerLeave={() => setHovered(false)}
        onPointerDown={beginDrag}
        onDoubleClick={() => onReset?.()}
        onKeyDown={onKey}
      />
      {dragging ? (
        <div className={`resize-line ${edge === 'left' ? 'is-left' : ''}`} style={{ left: lineX }} aria-hidden>
          <span className="mono">{Math.round(value)}px</span>
        </div>
      ) : null}
    </>
  );
}
