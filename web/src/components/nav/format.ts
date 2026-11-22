// Display helpers shared by the navigation column and the new-session page.
//
// Both are pure functions over numbers and strings: no clock is read unless the
// caller passes one, because a test that has to wait for a real wall clock is a
// test that fails at midnight.

/**
 * formatRelative renders an age as a short Chinese phrase: "刚刚", "5 分钟前",
 * "3 小时前", "昨天", "4 天前", and finally a plain date for anything older than
 * a week. A non-positive or non-finite timestamp (a summary that never got one)
 * is "—" rather than "56 年前": the row says it does not know.
 */
export function formatRelative(ms: number, now: number = Date.now()): string {
  if (!Number.isFinite(ms) || ms <= 0) return '—';
  const diff = now - ms;
  if (!Number.isFinite(diff) || diff < 45_000) return '刚刚';
  const minutes = Math.floor(diff / 60_000);
  if (minutes < 60) return `${String(minutes)} 分钟前`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${String(hours)} 小时前`;
  const days = Math.floor(hours / 24);
  if (days === 1) return '昨天';
  if (days < 7) return `${String(days)} 天前`;
  const date = new Date(ms);
  const pad = (value: number): string => String(value).padStart(2, '0');
  return `${String(date.getFullYear())}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}

/**
 * shortWorkspace keeps the last two path segments so a session list can say
 * where it lives without a column of `C:\\Users\\someone\\src\\…`. Windows
 * separators are normalised to '/' only for display; no path is rewritten.
 */
export function shortWorkspace(workspace: string): string {
  const trimmed = workspace.replace(/[\\/]+$/, '');
  if (trimmed === '') return workspace;
  const parts = trimmed.split(/[\\/]+/);
  if (parts.length <= 2) return trimmed;
  return `…/${parts.slice(-2).join('/')}`;
}
