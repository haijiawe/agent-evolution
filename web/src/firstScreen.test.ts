// L-05: the first screen must not carry Morrow's scoped CSS or its four
// @font-face families. Vite happens to split them today, but a future edit that
// adds `import './morrow/shell/morrow.css'` back to main.tsx would silently pull
// ~40 KB of rules and five font files back into every first load. This is a
// source-level guard, not a byte count: it fails before the build does.
import { describe, expect, it } from 'vitest';
import main from './main.tsx?raw';
import preview from './morrow/shell/MorrowPreviewPage.tsx?raw';
import drawer from './components/session/SessionUtilities.tsx?raw';
import fonts from './morrow/shared/fonts.ts?raw';

describe('first screen does not pay for Morrow', () => {
  it('main.tsx imports neither Morrow CSS nor fontsource', () => {
    expect(main).not.toMatch(/^import\s+['"][^'"]*morrow/m);
    expect(main).not.toContain('@fontsource');
  });

  it('the Morrow entry and the production drawer own their CSS and fonts', () => {
    expect(preview).toContain("import './morrow.css'");
    expect(preview).toContain("import '../shared/fonts'");
    expect(drawer).toContain("import '../../morrow/shell/morrow.css'");
    expect(drawer).toContain("import '../../morrow/shared/fonts'");
    expect(fonts).toContain("import '@fontsource-variable/manrope/wght.css'");
    expect(fonts).toContain("import '@fontsource-variable/newsreader/wght.css'");
    expect(fonts).toContain("import '@fontsource-variable/noto-serif-sc/wght.css'");
    expect(fonts).toContain("import '@fontsource/jetbrains-mono/400.css'");
    expect(fonts).toContain("import '@fontsource/jetbrains-mono/500.css'");
  });
});
