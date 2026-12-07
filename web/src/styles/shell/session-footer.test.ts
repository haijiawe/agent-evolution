// The session footer is production CSS, not the Morrow preview shell. Two
// failures are invisible in jsdom but obvious in a browser, so pin them here:
// a tool catalogue capped at 34vh clips inside the card, and Morrow-only
// variables leave every border and muted label unpainted.
import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';

const css = readFileSync('src/styles/shell/session-footer.css', 'utf8');

function block(selector: string): string {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  return new RegExp(`${escaped}\\s*\\{([^}]*)\\}`, 's').exec(css)?.[1] ?? '';
}

describe('session-footer.css', () => {
  it('lets the tool catalogue grow inside the card instead of clipping at 34vh', () => {
    const tools = block('.session-details .capabilities');
    expect(tools).toContain('max-height: none');
    expect(tools).toContain('overflow: visible');
  });

  it('does not use variables that only exist under the Morrow preview root', () => {
    expect(css).not.toMatch(/var\(--(line|surface|text-3|patina|danger|code-bg)\)/);
  });
});
