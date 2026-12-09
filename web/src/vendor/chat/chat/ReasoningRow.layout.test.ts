// jsdom has no layout engine, so the real failure (a 24px collapsed root clipping
// the 32px disclosure head) is invisible in the interaction tests. Pin the two
// declarations that keep the thinking preview from turning into a row of dashes.
import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';

const css = readFileSync('src/vendor/chat/chat/ReasoningRow.module.css', 'utf8');

function block(selector: string): string {
  const start = css.indexOf(`${selector} {`);
  if (start === -1) return '';
  const open = css.indexOf('{', start);
  const close = css.indexOf('}', open);
  return css.slice(open + 1, close);
}

describe('ReasoningRow collapsed layout', () => {
  it('keeps the collapsed row as tall as its disclosure head', () => {
    expect(block('.root:not([data-expanded])')).toContain('height: calc(32px + var(--content-font-delta, 0px));');
  });

  it('does not let the fixed title shrink into two lines', () => {
    const title = block('.title');
    expect(title).toContain('flex: 0 0 auto');
    expect(title).toContain('white-space: nowrap');
  });
});
