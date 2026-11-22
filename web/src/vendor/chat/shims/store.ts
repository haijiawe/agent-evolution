// DSH 的 store 包（defineStore/快照订阅）没有随包发布源码，这一层是我们按
// 调用点写的最小实现：一个按 key 的不可变快照 + React 外置订阅。
// 原件只用到三件事：读快照、订阅变化、改一份草稿。这里是它们的真实实现，
// 不是占位——defineStore 的 actions 直接改草稿，改完通知订阅者。

import { useCallback, useSyncExternalStore } from 'react';

/** 一个可以订阅的只读快照。 */
export interface ObservableSnapshot<T> {
  getSnapshot(): T;
  subscribe(listener: () => void): () => void;
}

/** 可写快照：内部发布新值，并通知所有订阅者。 */
export interface MutableSnapshot<T> extends ObservableSnapshot<T> {
  set(next: T): void;
}

/**
 * 造一个可写快照。
 * 值相同就不通知——否则每个 resolve 都会把所有订阅者叫醒一次。
 */
export function createSnapshotStore<T>(initial: T): MutableSnapshot<T> {
  let value = initial;
  const listeners = new Set<() => void>();
  return {
    getSnapshot: () => value,
    subscribe: (listener) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    set: (next) => {
      if (Object.is(next, value)) return;
      value = next;
      for (const listener of [...listeners]) listener();
    },
  };
}

/** 通知一组订阅者；原件显式调用它来广播一次批量变更。 */
export function notifySubscribers(listeners: Iterable<() => void>): void {
  for (const listener of [...listeners]) listener();
}

// 参数用 any[] 是刻意的：约束写成 never[] 会把 events 的形参上下文定型成 never，
// 于是 defineStore 推出来的动作签名是 (turn: never, ...)，赋值给 ChatActions 就失败。
type ActionMap<State> = Record<string, (draft: State, ...args: any[]) => void>;

/**
 * 一份会话级状态 + 它的动作。
 * actions 收的是草稿（DSH 的写法），所以这里每次调用都复制一份、改副本、
 * 再整体发布——订阅者因此永远读到不可变的值。
 */
export interface EngineStoreHandle<State, Actions> {
  useStore<T>(selector: (state: Readonly<State>) => T): T;
  useActions(): Actions;
  snapshot(): Readonly<State>;
}

export function defineStore<State extends object, Actions extends ActionMap<State>>(spec: {
  init: () => State;
  actions: Actions;
}): EngineStoreHandle<State, { [K in keyof Actions]: (...args: Parameters<Actions[K]> extends [State, ...infer Rest] ? Rest : never) => void }> {
  type Bound = { [K in keyof Actions]: (...args: Parameters<Actions[K]> extends [State, ...infer Rest] ? Rest : never) => void };
  const store = createSnapshotStore<State>(spec.init());
  const bound = {} as Bound;
  for (const name of Object.keys(spec.actions) as (keyof Actions)[]) {
    const action = spec.actions[name];
    bound[name] = ((...args: unknown[]) => {
      const draft = structuredClone(store.getSnapshot());
      (action as unknown as (draft: State, ...rest: unknown[]) => void)(draft, ...args);
      store.set(draft);
    }) as Bound[typeof name];
  }
  return {
    snapshot: store.getSnapshot,
    useStore: <T,>(selector: (state: Readonly<State>) => T): T =>
      useSyncExternalStore(store.subscribe, () => selector(store.getSnapshot())),
    useActions: () => {
      return bound;
    },
  };
}

/** 把一个选择器包成稳定的订阅回调（原件的 hooks 需要稳定身份）。 */
export function useSnapshots<T>(source: ObservableSnapshot<T>): T {
  const subscribe = useCallback((listener: () => void) => source.subscribe(listener), [source]);
  return useSyncExternalStore(subscribe, source.getSnapshot);
}
