// 会话图片加载器：把日志里的 attachment id 换成 <img> 能吃的 object URL。
//
// 服务端把附件按 `Content-Disposition: attachment` + `nosniff` 发出来，这是对的：
// 上传的 SVG/HTML 不能在本应用的 origin 里当文档跑。但同一个响应作为 fetch 的
// blob 读出来、再用 object URL 交给 <img>，就不会执行文档，也不会把 token 写进
// img 的 URL。这里做的正是这一步。
//
import type { ImageAttachment } from '../../vendor/chat/contract/nodes';
import type { LoadImage } from '../../vendor/chat/contract/slots';
import { HeaderVersion } from '../../api/core/protocol';
import { t as tx } from '../../i18n';


export interface ImageLoaderSource {
  sessionId: string;
  token: string;
  baseUrl?: string;
}

export interface SessionImageLoader {
  load: LoadImage;
  dispose(): void;
}

function endpointFor(source: ImageLoaderSource, id: string): string {
  const base = source.baseUrl === undefined || source.baseUrl === '' ? '' : source.baseUrl.replace(/\/$/, '');
  return `${base}/api/sessions/${encodeURIComponent(source.sessionId)}/attachments/${encodeURIComponent(id)}`;
}

/**
 * One loader per mounted session. The cache is keyed by blob id and owned by the
 * loader, so a reader can remount the transcript without re-downloading every
 * image; `dispose` is called on session change and revokes the URLs it made.
 *
 * A rejected load is removed from the cache so a retry can work; a resolved one
 * is kept until dispose. There is no unbounded growth: the server caps each
 * message at 10 attachments and an id is stable for the whole session.
 */
export function createSessionImageLoader(source: ImageLoaderSource): SessionImageLoader {
  const pending = new Map<string, Promise<string>>();
  const made = new Map<string, string>();

  const load: LoadImage = (attachment: ImageAttachment) => {
    if (attachment.url !== undefined && attachment.url !== '') {
      return Promise.resolve(attachment.url);
    }
    const id = attachment.id;
    if (id === undefined || id === '') {
      return Promise.reject(new Error(tx("dyn.c2b7c81b95")));
    }
    const cached = pending.get(id);
    if (cached !== undefined) return cached;

    const request = fetch(endpointFor(source, id), {
      // The route is private and immutable; the authorization header must not
      // be turned into a URL query. `include` keeps cookie-authenticated dev
      // setups working when the token is empty.
      credentials: 'include',
      cache: 'force-cache',
      headers: {
        Accept: 'image/*',
        [HeaderVersion]: '1',
        ...(source.token === '' ? {} : { Authorization: `Bearer ${source.token}` }),
      },
    })
      .then(async (response) => {
        if (!response.ok) {
          throw new Error(tx("dyn.fa7e5f2d72", { v1: String(response.status) }));
        }
        const raw = await response.blob();
        // A blob URL's type is what the browser will use for <img>; the route
        // deliberately sends octet-stream when the log did not name a type.
        const type =
          attachment.mimeType !== undefined && attachment.mimeType.startsWith('image/')
            ? attachment.mimeType
            : raw.type;
        const blob = type === raw.type ? raw : new Blob([raw], { type });
        const url = URL.createObjectURL(blob);
        made.set(id, url);
        return url;
      })
      .catch((error: unknown) => {
        pending.delete(id);
        throw error;
      });

    pending.set(id, request);
    return request;
  };

  return {
    load,
    dispose(): void {
      pending.clear();
      for (const url of made.values()) URL.revokeObjectURL(url);
      made.clear();
    },
  };
}
