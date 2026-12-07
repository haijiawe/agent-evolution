// Morrow's four font families, imported only by the lazy Morrow entries
// (#/morrow and the production SessionUtilities drawer). Keeping these out of
// main.tsx means the first screen does not parse five @font-face sheets for a
// surface the reader may never open.
import '@fontsource-variable/manrope/wght.css';
import '@fontsource-variable/newsreader/wght.css';
import '@fontsource-variable/noto-serif-sc/wght.css';
import '@fontsource/jetbrains-mono/400.css';
import '@fontsource/jetbrains-mono/500.css';
