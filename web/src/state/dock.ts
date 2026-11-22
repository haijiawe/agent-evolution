// 每会话的停靠面板状态（阶段二核心）。
//
// 为什么放内存而不是 localStorage：刷新重置是可接受的，DSH 也是这样；持久化会把
// 一个会话的选择漏进另一个会话，还要处理版本迁移，得不偿失。
//
// 为什么快照身份要稳定：useSyncExternalStore 用 Object.is 比对快照，没变就返回同一个
// 对象，否则每次读取都会触发一次无意义的渲染。

export type DockTab = 'files' | 'terminal' | 'manuscript';

export interface DockState {
  open: boolean;
  active: DockTab;
  fullscreen: boolean;
}

/** 一个能力包声明的停靠信息。tabs 用 string，因为它是从 wire 的 JSON 读回来的。 */
export interface DockPack {
  dock: string;
  tabs: readonly string[];
}

const DOCK_TABS: readonly DockTab[] = ['files', 'terminal', 'manuscript'];

function isDockTab(value: string): value is DockTab {
  return (DOCK_TABS as readonly string[]).includes(value);
}

/** 未初始化的会话读到的常量。冻结保证所有调用拿到的是同一个对象。 */
export const IDLE_DOCK: DockState = Object.freeze({
  open: false,
  active: 'files',
  fullscreen: false,
});

/**
 * 纯函数：能力包决定第一次打开的样子。不读也不写任何外部状态，测试可以直接调用。
 *
 * dock 是 'none'、不在 tabs 里、或根本不是合法的 tab 名 —— 一律当作没有声明，关着。
 */
export function defaultDockForPack(pack: DockPack): DockState {
  if (pack.dock === 'none' || !isDockTab(pack.dock) || !pack.tabs.includes(pack.dock)) {
    return { open: false, active: 'files', fullscreen: false };
  }
  return { open: true, active: pack.dock, fullscreen: false };
}

/**
 * 每会话一份停靠状态。subscribe/getSnapshot 的身份稳定，直接喂给 useSyncExternalStore。
 *
 * applyPack 与手动 setter 共用同一个「已初始化」集合：一个会话只要被碰过（无论是包开页
 * 还是用户先动手），包就再也盖不回去。这正是「用户的开关不能被包反复覆盖」那条要求。
 */
export class DockStore {
  private readonly states = new Map<string, DockState>();
  private readonly initialized = new Set<string>();
  private readonly listeners = new Set<() => void>();

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  getSnapshot = (sessionId: string): DockState => this.states.get(sessionId) ?? IDLE_DOCK;

  setActive(sessionId: string, tab: DockTab): void {
    this.markInitialized(sessionId);
    const current = this.getSnapshot(sessionId);
    if (current.active === tab) return;
    this.commit(sessionId, { ...current, active: tab });
  }

  setFullscreen(sessionId: string, next: boolean): void {
    this.markInitialized(sessionId);
    const current = this.getSnapshot(sessionId);
    if (current.fullscreen === next) return;
    this.commit(sessionId, { ...current, fullscreen: next });
  }

  setOpen(sessionId: string, next: boolean): void {
    this.markInitialized(sessionId);
    const current = this.getSnapshot(sessionId);
    if (current.open === next) return;
    this.commit(sessionId, { ...current, open: next });
  }

  /**
   * 只在第一次见到这个会话时按包开页；之后绝不覆盖用户的手动选择。
   *
   * 手动 setActive/setFullscreen/setOpen 也会把这个会话记成已初始化，所以即使用户
   * 抢在 applyPack 之前操作，包也不会把他们的选择盖回去。
   */
  applyPack(sessionId: string, pack: DockPack): void {
    if (this.initialized.has(sessionId)) return;
    this.initialized.add(sessionId);
    this.commit(sessionId, defaultDockForPack(pack));
  }

  /** 这个会话是否已经被初始化过（包开页或手动操作都算）。测试与调试用。 */
  isInitialized(sessionId: string): boolean {
    return this.initialized.has(sessionId);
  }

  private markInitialized(sessionId: string): void {
    this.initialized.add(sessionId);
  }

  private commit(sessionId: string, next: DockState): void {
    this.states.set(sessionId, next);
    // 复制一份再遍历：监听器里若取消订阅，不会打乱本次通知。
    for (const listener of [...this.listeners]) listener();
  }
}

/** 一个进程内共享的实例；lead 想自己 new 一个也完全可以。 */
export const dockStore = new DockStore();
