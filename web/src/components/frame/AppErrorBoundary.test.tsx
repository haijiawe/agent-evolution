import { describe, expect, it, vi } from 'vitest';
import type { ReactNode } from 'react';
import { AppErrorBoundary } from './AppErrorBoundary';
import { mount } from '../../test/render';

function Boom(): ReactNode {
  throw new Error('boom in the shell');
}

describe('AppErrorBoundary', () => {
  it('keeps the document alive and shows the failure instead of a blank page', () => {
    const spy = vi.spyOn(console, 'error').mockImplementation(() => {});
    const view = mount(
      <AppErrorBoundary>
        <Boom />
      </AppErrorBoundary>,
    );
    const text = view.container.textContent ?? '';
    expect(view.container.querySelector('[data-testid="app-error-screen"]')).not.toBeNull();
    expect(text).toContain('这一页没有渲染出来');
    expect(text).toContain('boom in the shell');
    expect(text).toContain('重新加载');
    expect(spy).toHaveBeenCalled();
    view.unmount();
    spy.mockRestore();
  });
});
