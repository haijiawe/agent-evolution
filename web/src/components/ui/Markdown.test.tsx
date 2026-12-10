import { afterEach, describe, expect, it } from 'vitest';
import { Markdown, setExternalLinkOpener } from './Markdown';
import { interact, mount, type Mounted } from '../../test/render';

let live: Mounted | null = null;

afterEach(() => {
  live?.unmount();
  live = null;
  setExternalLinkOpener(null);
});

function linkOf(container: HTMLElement): HTMLAnchorElement {
  const link = container.querySelector('a');
  if (link === null) throw new Error('no link');
  return link;
}

describe('Markdown external links', () => {
  it('lets the app intercept a plain HTTP(S) click', () => {
    const seen: string[] = [];
    setExternalLinkOpener((url) => {
      seen.push(url);
      return true;
    });
    live = mount(<Markdown text="[docs](https://example.com/a)" />);
    const event = new MouseEvent('click', { bubbles: true, cancelable: true, button: 0 });
    interact(() => {
      linkOf(live!.container).dispatchEvent(event);
    });
    expect(seen).toEqual(['https://example.com/a']);
    expect(event.defaultPrevented).toBe(true);
  });

  it('leaves modified clicks and non-HTTP links to the browser', () => {
    const seen: string[] = [];
    setExternalLinkOpener((url) => {
      seen.push(url);
      return true;
    });
    live = mount(<Markdown text="[docs](https://example.com/a) and [mail](mailto:a@b.c)" />);
    const links = live.container.querySelectorAll('a');
    const modified = new MouseEvent('click', { bubbles: true, cancelable: true, button: 0, ctrlKey: true });
    interact(() => {
      links[0]?.dispatchEvent(modified);
    });
    const mail = new MouseEvent('click', { bubbles: true, cancelable: true, button: 0 });
    interact(() => {
      links[1]?.dispatchEvent(mail);
    });
    expect(seen).toEqual([]);
    expect(modified.defaultPrevented).toBe(false);
    expect(mail.defaultPrevented).toBe(false);
  });
});
