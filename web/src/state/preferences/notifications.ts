// 桌面通知的最小封装。只做三件事：问权限、看权限、在有权限时发一条。
//
// 不把 Notification 的判断散在 App 里：浏览器可能没有这个 API，权限也可能被拒绝；
// 设置页需要把「开不了」的原因说出来，而不是把开关画成已开启。

export type NotificationPermissionView = NotificationPermission | 'unsupported';

/** 当前浏览器对桌面通知的态度。没有 API 时返回 'unsupported'。 */
export function notificationPermission(): NotificationPermissionView {
  if (typeof window === 'undefined' || !('Notification' in window)) return 'unsupported';
  return window.Notification.permission;
}

/**
 * 在用户手势里请求一次权限。已授予就直接返回，不再弹窗；浏览器不支持时也不假装。
 */
export async function requestNotificationPermission(): Promise<NotificationPermissionView> {
  if (typeof window === 'undefined' || !('Notification' in window)) return 'unsupported';
  if (window.Notification.permission === 'granted') return 'granted';
  try {
    return await window.Notification.requestPermission();
  } catch {
    return window.Notification.permission;
  }
}

/**
 * 发一条系统通知。页面在前台时不发：读者已经看着屏幕，再弹一次只是噪音。
 * 调用方负责决定「这件事该不该提醒」；这里只负责渠道是否可用。
 */
export function postDesktopNotification(title: string, body: string, tag?: string): boolean {
  if (typeof document === 'undefined' || document.visibilityState !== 'hidden') return false;
  if (notificationPermission() !== 'granted') return false;
  try {
    const notification = new window.Notification(title, {
      body,
      ...(tag === undefined ? {} : { tag }),
    });
    notification.onclick = () => {
      window.focus();
      notification.close();
    };
    return true;
  } catch {
    return false;
  }
}
