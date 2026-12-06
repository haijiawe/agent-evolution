/**
 * AppFrame — the three-column shell (sidebar | centre | right column).
 *
 * Ported from dsh-client-ui-layout 0.2.2-rc.5 (MIT), src/client/AppFrame.tsx
 * and src/client/AppFrame.module.css, then reduced to a controlled component:
 * the caller owns the widths and the collapsed flag and hears every change
 * through the callbacks. No framework shares, no store — plain props.
 *
 * Geometry lives in ./columns.ts. This file owns the grid tracks, the
 * responsive presentation (rail below SIDEBAR_AUTO_COLLAPSE, modal drawer
 * below SIDEBAR_DRAWER_BREAKPOINT), Mod+B toggling, and the right-column drag
 * handle. The right handle tracks pointermove on window (not pointer capture on
 * its own box) so a fast drag that leaves the 6px strip keeps moving the
 * column instead of dropping the gesture.
 *
 * The frame never paints a hard-coded colour: styles/frame.css references only
 * the shared CSS variables.
 */
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import type { CSSProperties, PointerEvent as ReactPointerEvent, ReactNode } from 'react';
import {
  CENTER_MIN,
  RIGHTBAR_MIN,
  RIGHTBAR_DEFAULT_RATIO,
  SIDEBAR_COLLAPSED,
  SIDEBAR_DEFAULT,
  SIDEBAR_DRAWER_BREAKPOINT,
  clampWidth,
  computeColumns,
} from './columns';
import './frame.css';
import { t as ui } from '../../i18n';


/** Drag-handle keyboard step, in px (one arrow press). */
const KEYBOARD_STEP = 24;
/** The right handle straddles the column border by half its width. */
const HANDLE_EDGE = 3;

export interface AppFrameProps {
  /** Left column content. */
  sidebar: ReactNode;
  /** Centre column content. */
  children: ReactNode;
  /** Right column content; null (or omitted) means there is no right column. */
  right?: ReactNode | null;
  /** Sidebar width preference in px. Defaults to SIDEBAR_DEFAULT. */
  sidebarWidth?: number;
  /** Right column width preference in px; defaults to RIGHTBAR_DEFAULT_RATIO. */
  rightWidth?: number;
  /** When true the sidebar is the collapsed rail (or the closed drawer). */
  collapsed?: boolean;
  /** Called with the next collapsed flag (Mod+B, drawer dismiss). */
  onCollapsedChange?: (next: boolean) => void;
  /** Called with the next sidebar width during a drag. */
  onSidebarWidthChange?: (px: number) => void;
  /** Called with the next right-column width during a drag. */
  onRightWidthChange?: (px: number) => void;
  /**
   * 右栏占满除左栏以外的全部宽度，中列收成 0 宽但**保持挂载**。
   *
   * 为什么不是卸载中列：转录的滚动位置、composer 里没发出去的字都在里面，
   * 退出全屏要回到原样。为什么不走 computeColumns：那条路把右栏封顶在 0.7 视口
   * （让位规则），全屏是操作者明确要的例外，所以这里单独算。
   */
  rightFullscreen?: boolean;
  /**
   * Below the wide layout the right column becomes a slide-over instead of a
   * grid track. The occupant stays mounted (open editors keep their drafts),
   * but it covers the centre only while `rightOverlayOpen` is true.
   */
  rightOverlay?: boolean;
  /** Whether the slide-over is open. Ignored unless `rightOverlay`. */
  rightOverlayOpen?: boolean;
  /** Called when the slide-over mask or Escape asks to close it. */
  onRightOverlayClose?(): void;
}

/** Read the frame width from the window; jsdom reports 0 box widths. */
function readViewport(): number {
  if (typeof window === 'undefined') return 0;
  const width = window.innerWidth;
  return Number.isFinite(width) && width > 0 ? width : 0;
}

export function AppFrame(props: AppFrameProps): React.JSX.Element {
  const {
    sidebar,
    children,
    right = null,
    sidebarWidth = SIDEBAR_DEFAULT,
    rightWidth,
    collapsed = false,
    onCollapsedChange,
    onRightWidthChange,
    rightFullscreen = false,
    rightOverlay = false,
    rightOverlayOpen = false,
    onRightOverlayClose,
  } = props;

  const [viewport, setViewport] = useState<number>(readViewport);
  const [dragging, setDragging] = useState(false);
  const rightRef = useRef<HTMLDivElement | null>(null);
  const overlayReturnFocus = useRef<HTMLElement | null>(null);
  const onRightOverlayCloseRef = useRef(onRightOverlayClose);
  onRightOverlayCloseRef.current = onRightOverlayClose;

  // Track the window width (the real frame is the window in this milestone).
  useEffect(() => {
    const onResize = (): void => setViewport(readViewport());
    onResize();
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, []);

  // Responsive presentation. Below the auto-collapse line the rail is the
  // default, but a manual expand is allowed (we do not force-collapse the prop;
  // the caller's `collapsed` stays authoritative, and Mod+B still works).
  const drawer = viewport > 0 && viewport < SIDEBAR_DRAWER_BREAKPOINT;
  // In drawer mode the sidebar is a modal drawer: it covers the centre only
  // when the caller has it un-collapsed.
  const drawerOpen = drawer && !collapsed;
  const hasRight = right !== null && right !== undefined;
  const overlay = hasRight && rightOverlay;
  const overlayOpen = overlay && rightOverlayOpen;

  const rightPreference = rightWidth ?? Math.round(viewport * RIGHTBAR_DEFAULT_RATIO);

  // Sidebar track width in the grid: rail when collapsed, preference otherwise.
  // In drawer mode the sidebar is out of flow, so its track is 0.
  const sidebarTrack = drawer
    ? 0
    : collapsed
      ? SIDEBAR_COLLAPSED
      : clampWidth(sidebarWidth, 0, 10_000);

  const frameWidth = viewport || SIDEBAR_DEFAULT + CENTER_MIN + RIGHTBAR_MIN;
  // 全屏只在宽屏有意义：抽屉模式下右栏本来就收着，不给它让位。
  const fullscreen = hasRight && rightFullscreen && !drawer && !overlay;
  // The right track exists only when there is a right occupant and it can fit.
  // An overlay owns no track: the centre keeps its width and the panel slides
  // over it.
  const rightTrack = overlay
    ? 0
    : fullscreen
      ? Math.max(0, frameWidth - sidebarTrack)
      : hasRight
        ? computeColumns(frameWidth, collapsed ? 0 : sidebarWidth, rightPreference, SIDEBAR_COLLAPSED).rightbar
        : 0;

  const centerMin = rightTrack === 0 || fullscreen ? 0 : CENTER_MIN;
  const gridTemplateColumns = drawer
    ? 'minmax(0, 1fr)'
    : fullscreen
      ? `${sidebarTrack}px 0px minmax(0px, ${rightTrack}px)`
      : `${sidebarTrack}px minmax(${centerMin}px, 1fr) minmax(0px, ${rightTrack}px)`;

  // Mod+B / Ctrl+B toggles the sidebar. Ignores auto-repeat and other modifiers.
  const onCollapsedChangeRef = useRef(onCollapsedChange);
  onCollapsedChangeRef.current = onCollapsedChange;
  const collapsedRef = useRef(collapsed);
  collapsedRef.current = collapsed;
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent): void => {
      if (event.repeat) return;
      if (!(event.metaKey || event.ctrlKey) || event.altKey || event.shiftKey) return;
      if (event.key !== 'b' && event.key !== 'B') return;
      event.preventDefault();
      onCollapsedChangeRef.current?.(!collapsedRef.current);
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  // ---- right-column drag handle -------------------------------------------
  // Track pointermove on window for the whole gesture; origin is captured at
  // pointerdown so dx never compounds. Keyboard moves in KEYBOARD_STEP chunks.
  const dragOrigin = useRef(0);
  const dragBase = useRef(0);
  const draggingRef = useRef(false);
  const onRightWidthChangeRef = useRef(onRightWidthChange);
  onRightWidthChangeRef.current = onRightWidthChange;

  const stopDrag = useCallback(() => {
    if (!draggingRef.current) return;
    draggingRef.current = false;
    setDragging(false);
  }, []);

  const onHandlePointerDown = useCallback((event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    event.preventDefault();
    dragOrigin.current = event.clientX;
    dragBase.current = rightTrack;
    draggingRef.current = true;
    setDragging(true);
  }, [rightTrack]);

  useEffect(() => {
    if (!dragging) return;
    const onMove = (event: PointerEvent): void => {
      if (!draggingRef.current) return;
      // Dragging the right edge moves the panel the opposite way.
      const next = dragBase.current - (event.clientX - dragOrigin.current);
      onRightWidthChangeRef.current?.(Math.round(next));
    };
    const onUp = (): void => stopDrag();
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
    window.addEventListener('pointercancel', onUp);
    return () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
      window.removeEventListener('pointercancel', onUp);
    };
  }, [dragging, stopDrag]);

  const onHandleKeyDown = useCallback((event: React.KeyboardEvent<HTMLDivElement>) => {
    if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
    event.preventDefault();
    // Right arrow widens the right column, so it moves toward the centre.
    const delta = event.key === 'ArrowRight' ? -KEYBOARD_STEP : KEYBOARD_STEP;
    const base = rightWidth ?? rightTrack ?? rightPreference;
    onRightWidthChangeRef.current?.(Math.round(base + delta));
  }, [rightWidth, rightTrack, rightPreference]);

  // ---- slide-over focus & dismissal --------------------------------------
  // The panel is a dialog only while it covers the centre. Escape closes it and
  // focus returns to the control that opened it; without the return, focus would
  // sit inside a hidden track after the panel closes.
  useEffect(() => {
    if (!overlayOpen) return;
    overlayReturnFocus.current =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    // The panel is mounted but its open styles and the browser's focusability
    // settle on the next paint. Focusing synchronously loses the race on a
    // slower runner: `focus()` on a still-hidden node is a no-op. Retry across
    // a few frames, stopping as soon as the browser accepted the focus.
    let frame = 0;
    let attempts = 0;
    const focusClose = (): void => {
      const target =
        rightRef.current?.querySelector<HTMLElement>('[data-testid="dock-close"]');
      if (target !== null && target !== undefined) {
        target.focus();
        if (document.activeElement === target) return;
      }
      if (attempts >= 60) return;
      attempts += 1;
      frame = window.requestAnimationFrame(focusClose);
    };
    frame = window.requestAnimationFrame(focusClose);
    const onKeyDown = (event: KeyboardEvent): void => {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        onRightOverlayCloseRef.current?.();
        return;
      }
      if (event.key !== 'Tab' || rightRef.current === null) return;
      // Keep Tab inside the dialog. Hidden tabpanels are skipped because their
      // controls are not part of the current panel.
      const focusable = [...rightRef.current.querySelectorAll<HTMLElement>(
        'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
      )].filter((element) => element.closest('[hidden]') === null);
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      if (first === undefined || last === undefined) return;
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => {
      window.cancelAnimationFrame(frame);
      window.removeEventListener('keydown', onKeyDown, true);
      overlayReturnFocus.current?.focus();
    };
  }, [overlayOpen]);

  // ---- grid style ---------------------------------------------------------
  const frameStyle: CSSProperties = useMemo(() => ({
    gridTemplateColumns,
    // The only transition is grid-template-columns, and only when not dragging.
    ...(dragging ? { transition: 'none' } : {}),
  }), [gridTemplateColumns, dragging]);

  const className = [
    'frame',
    dragging ? 'frame-dragging' : '',
    drawer ? 'frame-drawer' : '',
    collapsed ? 'frame-collapsed' : '',
    overlayOpen ? 'frame-right-open' : '',
  ].filter(Boolean).join(' ');

  return (
    <div className={className} style={frameStyle} data-dragging={dragging || undefined}>
      {drawer ? (
        <>
          {drawerOpen && (
            <div
              className="frame-drawer-mask"
              data-testid="frame-drawer-mask"
              aria-hidden="true"
              onClick={() => onCollapsedChangeRef.current?.(true)}
            />
          )}
          <div
            className="frame-sidebar frame-sidebar-drawer"
            data-testid="frame-sidebar"
            style={{ width: Math.min(sidebarWidth || SIDEBAR_DEFAULT, Math.max(0, viewport - 48)) }}
            onClick={(event) => {
              // A navigation click inside the drawer closes it.
              if (drawerOpen && (event.target as HTMLElement).closest('a, button')) {
                onCollapsedChangeRef.current?.(true);
              }
            }}
          >
            {sidebar}
          </div>
        </>
      ) : (
        <div className="frame-sidebar" data-testid="frame-sidebar">
          {sidebar}
        </div>
      )}
      {drawer && !drawerOpen && (
        <button
          type="button"
          className="frame-drawer-open"
          data-testid="frame-drawer-open"
          aria-label={ui('ui.ef97660135')}
          aria-expanded={false}
          title={ui('ui.589a159954')}
          onClick={() => onCollapsedChangeRef.current?.(false)}
        >
          <span aria-hidden="true">☰</span>
        </button>
      )}
      <div className="frame-centre" data-testid="frame-centre">{children}</div>
      {overlayOpen && (
        <div
          className="frame-right-mask"
          data-testid="frame-right-mask"
          aria-hidden="true"
          onClick={() => onRightOverlayClose?.()}
        />
      )}
      {hasRight && (
        <div
          ref={rightRef}
          className={overlay ? 'frame-right frame-right-overlay' : 'frame-right'}
          data-testid="frame-right"
          data-right-open={overlay ? overlayOpen : rightTrack > 0}
          data-right-overlay={overlay || undefined}
          data-fullscreen={fullscreen || undefined}
          role={overlay ? 'dialog' : undefined}
          aria-modal={overlayOpen || undefined}
          aria-label={overlay ? ui('停靠面板') : undefined}
        >
          {right}
        </div>
      )}
      {hasRight && rightTrack > 0 && !fullscreen && (
        <div
          className="frame-grip frame-grip-right"
          data-testid="frame-grip-right"
          role="separator"
          aria-label={ui('ui.ef28072894')}
          aria-orientation="vertical"
          tabIndex={0}
          // `right` is measured from the frame's right edge, and the right
          // column is exactly rightTrack wide there.
          style={{ right: rightTrack - HANDLE_EDGE }}
          onPointerDown={onHandlePointerDown}
          onKeyDown={onHandleKeyDown}
        />
      )}
    </div>
  );
}
