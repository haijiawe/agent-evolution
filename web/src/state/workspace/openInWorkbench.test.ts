// 聊天列 ↔ 右栏的那条窄通道。它一旦静默吞掉一次请求，界面就表现为「点文件名
// 没反应」——所以这里钉的是「谁收到了」与「没人接时返回 false」。
import { describe, expect, it, vi } from 'vitest';
import { openInWorkbench, subscribeOpenInWorkbench } from './openInWorkbench';

describe('openInWorkbench', () => {
  it('没有订阅者时返回 false，而不是假装交出去了', () => {
    expect(openInWorkbench({ sessionId: 'nobody', path: 'src/a.rs' })).toBe(false);
  });

  it('订阅者收到路径与行号', () => {
    const seen: unknown[] = [];
    const off = subscribeOpenInWorkbench('s1', (request) => { seen.push(request); });
    expect(openInWorkbench({ sessionId: 's1', path: 'src/a.rs', line: 7 })).toBe(true);
    expect(seen).toEqual([{ sessionId: 's1', path: 'src/a.rs', line: 7 }]);
    off();
  });

  it('只交给同一个会话的订阅者', () => {
    const mine = vi.fn();
    const other = vi.fn();
    const offMine = subscribeOpenInWorkbench('s1', mine);
    const offOther = subscribeOpenInWorkbench('s2', other);
    openInWorkbench({ sessionId: 's1', path: 'src/a.rs' });
    expect(mine).toHaveBeenCalledTimes(1);
    expect(other).not.toHaveBeenCalled();
    offMine();
    offOther();
  });

  it('取消订阅之后再投递会返回 false', () => {
    const off = subscribeOpenInWorkbench('s1', () => {});
    off();
    expect(openInWorkbench({ sessionId: 's1', path: 'src/a.rs' })).toBe(false);
  });

  it('两个订阅者都收到，退掉一个不影响另一个', () => {
    const first = vi.fn();
    const second = vi.fn();
    const offFirst = subscribeOpenInWorkbench('s1', first);
    const offSecond = subscribeOpenInWorkbench('s1', second);
    offFirst();
    expect(openInWorkbench({ sessionId: 's1', path: 'src/a.rs' })).toBe(true);
    expect(first).not.toHaveBeenCalled();
    expect(second).toHaveBeenCalledTimes(1);
    offSecond();
  });
});
