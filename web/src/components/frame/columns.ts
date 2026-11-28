/**
 * Column geometry for the three-column shell.
 *
 * Ported from dsh-client-ui-layout 0.2.2-rc.5 (MIT), src/client/columns.ts.
 * The two function signatures and the letting-go order are kept so every caller
 * keeps its expectation: the right column shrinks to RIGHTBAR_MIN first, then
 * the occupant closes it (rightbar becomes 0 on its own), and only once the right
 * track is gone may the centre drop below CENTER_MIN.
 *
 * The default widths are no longer byte-for-byte DSH. 方案 C「双区工坊」把默认构图
 * 改成 248 / 约 0.55 / 余下：左栏是会话导航，中列只放对话，右栏是常驻画布。
 * 在 1440px 的窗口上这正好落到 248 + 400 + 792：对话是一条窄的遥控器，
 * 工作现场拿走剩下的宽度。窄窗仍按上面的让位顺序先收右栏，不牺牲对话的可读宽度。
 */

/** Resolved widths for one frame. */
export interface Columns {
  sidebar: number;
  center: number;
  rightbar: number;
}

/** Center width protected while the normal right column is open. */
export const CENTER_MIN = 400;
/** Sidebar drag clamp floor. */
export const SIDEBAR_MIN = 240;
/** Sidebar drag clamp ceiling. */
export const SIDEBAR_MAX = 360;
/** Sidebar width before any user drag. */
export const SIDEBAR_DEFAULT = 248;
/** Closed-sidebar rail: a 24px icon column between 16px horizontal paddings. */
export const SIDEBAR_COLLAPSED = 56;
/** Frame width below which the sidebar overlays the main content without a rail. */
export const SIDEBAR_DRAWER_BREAKPOINT = 768;
/** Viewport width below which the sidebar auto-collapses to the rail; a manual
 * toggle below it re-expands over the squeezed center. */
export const SIDEBAR_AUTO_COLLAPSE = 1024;
/** Right column drag clamp floor. */
export const RIGHTBAR_MIN = 300;
/** Maximum normal right panel width as a fraction of the frame. */
export const RIGHTBAR_MAX_RATIO = 0.7;
/** First-open right panel preference as a fraction of the frame. */
export const RIGHTBAR_DEFAULT_RATIO = 0.55;

/**
 * Clamp a panel width into its contract range.
 * @param px - requested width.
 * @param min - range lower bound.
 * @param max - range upper bound.
 * @returns the clamped width.
 */
export function clampWidth(px: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, Math.round(px)));
}

/**
 * Solve the three column widths for one viewport frame.
 * @param viewport - available frame width in px.
 * @param sidebar - sidebar width preference in px (0 = closed).
 * @param rightbar - requested right panel width in px (0 = no track).
 * @param collapsedWidth - track width of the closed sidebar; the default keeps
 *   the icon rail, 0 hides the column entirely.
 * @param centeredSidebar - place an expanded sidebar's edge at the frame midpoint.
 * @returns actual widths after shrinking or removing the right track; only
 *   without that track may the center fall below its minimum, down to zero.
 */
export function computeColumns(
  viewport: number,
  sidebar: number,
  rightbar: number,
  collapsedWidth = SIDEBAR_COLLAPSED,
  centeredSidebar = false,
): Columns {
  const s = sidebar === 0
    ? collapsedWidth
    : centeredSidebar
      ? viewport / 2
      : clampWidth(sidebar, SIDEBAR_MIN, SIDEBAR_MAX);
  const available = viewport - s - CENTER_MIN;
  const r = rightbar === 0 || available < RIGHTBAR_MIN
    ? 0
    : Math.min(available, clampWidth(rightbar, RIGHTBAR_MIN, viewport * RIGHTBAR_MAX_RATIO));
  return { sidebar: s, center: Math.max(0, viewport - s - r), rightbar: r };
}
