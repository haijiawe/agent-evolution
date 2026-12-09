// The app shell: one frame, three columns, hash routes.
//
// The shape is ported from dsh-client-ui-layout (MIT,
// @deepseek-ai/dsh-client-ui-layout 0.2.2-rc.5): a sidebar column, a centre
// column, and a right track whose occupant draws itself. What was taken, what
// was changed and why is written down in docs/16-chat-ui-port.md.
//
// A hash route is deliberate: this bundle is served from a Rust binary at '/',
// so /s/<id> would need a fallback route on the server; '#/s/<id>' does not.
import { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { AgentEvolutionClient, captureToken } from './api/core/client';
import { fetchHealth } from './api/control/health';
import type { SessionSummary } from './api/core/protocol';
import { StatusAwaitingApproval } from './api/core/protocol';
import { setWorkbenchesClient } from './api/workspace/workbenches';
import { AppFrame } from './components/frame/AppFrame';
import {
  RIGHTBAR_DEFAULT_RATIO,
  RIGHTBAR_MIN,
  SIDEBAR_AUTO_COLLAPSE,
  SIDEBAR_DEFAULT,
} from './components/frame/columns';
import { DockPanel, type DockTab } from './components/dock/DockPanel';
import { BrowserPanel } from './components/dock/BrowserPanel';
import { Presents } from './components/delivery/Presents';
import { openInWorkbench } from './state/workspace/openInWorkbench';
import { readFile } from './api/workspace/workbench';
import { TerminalPanel } from './components/ide/TerminalPanel';
// The width decision, not the workbench: importing the hook from Workbench.tsx
// dragged the editor, the diff list and the file tree into the first-screen
// chunk for every reader. The hook lives in ide/layout.ts for exactly this.
import { useWideLayout } from './components/ide/layout';
import { ManuscriptPage } from './components/manuscript/ManuscriptPage';
import { NewSessionPage, type CreateRequest } from './components/nav/NewSessionPage';
import { Sidebar } from './components/nav/Sidebar';
import { SessionView } from './components/session/SessionView';
// Morrow 预览是一条独立的、没有任何生产路径依赖的 hash 路由，所以它是懒加载：
// 首屏不该为它付字节。预算（scripts/bundle-budget.cjs）盯的就是首屏那份载荷，
// 而 `MorrowPreviewPage` 自己的 chunk 约 120.6 KB（入口壳约 3.5 KB）—— 留着它就是让每个
// 会话页的读者替一个对照页买单。
const MorrowPreviewPage = lazy(async () => {
  const module = await import('./morrow/shell/MorrowPreviewPage');
  return { default: module.MorrowPreviewPage };
});
// 设置中心同理：它只在 `#/settings` 这条 hash 路由下渲染，挂在 `route.name === 'settings'`
// 的那一个分支上，首屏任何一条路径都不会用到它。静态 import 会把它（以及它独占的
// `settings/*` 与 `settings.css`）算进 index-*.js，等于让每个会话页的读者替一个可能
// 永远不会打开的弹窗付字节。改成动态 import 之后它自己成一块，点开设置时才请求。
const SettingsPageLazy = lazy(async () => {
  const module = await import('./components/settings/SettingsPage');
  return { default: module.SettingsPage };
});
// The command surface is the same deal: it is only rendered while open, so a
// reader who never presses Ctrl+K never downloads it. Both halves share one
// chunk because they share one overlay vocabulary.
const CommandPaletteLazy = lazy(async () => {
  const module = await import('./components/command/CommandPalette');
  return { default: module.CommandPalette };
});
const ShortcutsDialogLazy = lazy(async () => {
  const module = await import('./components/command/CommandPalette');
  return { default: module.ShortcutsDialog };
});
import { DockStore, KNOWN_DOCK_TABS, withGlobalDockTabs } from './state/workspace/dock';
import { readRightWidth, writeRightWidth } from './state/app/frame';
import { TerminalStore } from './state/workspace/terminal';
import { WorkbenchesStore } from './state/workspace/workbenches';
import { dismissNotice, keepNoticeOpen, noteApiFailure, useQuotaNotice } from './state/app/notice';
import { loadPins, savePins } from './state/app/pins';
import { QuotaNoticeHost } from './vendor/chat/chat/QuotaNoticeHost';
import { t, useLocale } from './i18n';

// 停靠页的闭集在 state/workspace/dock.ts：包里声明的是数据，界面自己收敛成真有的页；
// 认不出来的名字丢掉而不是画一个空面板。`plan` 与 `browser` 不走包声明。

interface NewRoute {
  name: 'new';
}

interface SessionRoute {
  name: 'session';
  id: string;
}

interface SettingsRoute {
  name: 'settings';
}

// Morrow 预览壳：docs/18 的 Wave 1。它不是一条通往生产的路由——生产 AppFrame
// 保持原样，预览只是多了一个可以从里面随时退回来的 hash。
interface MorrowRoute {
  name: 'morrow';
}

type AppRoute = NewRoute | SessionRoute | SettingsRoute | MorrowRoute;

function parseRoute(hash: string): AppRoute {
  const match = /^#\/s\/(.+)$/.exec(hash);
  if (match !== null && match[1] !== undefined && match[1] !== '') {
    return { name: 'session', id: decodeURIComponent(match[1]) };
  }
  if (hash === '#/settings') return { name: 'settings' };
  // 预览路由带查询串（#/morrow?s=<id>），所以只比前缀，不要求整串相等。
  if (hash === '#/morrow' || hash.startsWith('#/morrow?')) return { name: 'morrow' };
  // Everything else lands on the new-session page. The old list screen is the
  // sidebar now, so an unknown hash has nowhere else honest to go.
  return { name: 'new' };
}

export interface AppProps {
  /** Injected in tests; production uses the URL/sessionStorage token. */
  baseUrl?: string;
}

export function App({ baseUrl }: AppProps) {
  // Read once, on mount: the token is stripped from the URL by captureToken so
  // it never lingers in the address bar, history or a screenshot.
  const [token] = useState(() => captureToken());
  const [route, setRoute] = useState<AppRoute>(() => parseRoute(window.location.hash));
  const [commandOpen, setCommandOpen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const locale = useLocale();

  // 设置是窗口级 dialog，不是一条把主内容换成设置页的路由：打开时底下的会话
  // 必须留在原地。这里记住最后一个非设置路由，设置覆盖层下面的 AppFrame 继续
  // 按它渲染；关闭时再回到打开设置前的 hash。
  const lastRoute = useRef<AppRoute>(route.name === 'settings' ? { name: 'new' } : route);
  const settingsReturnHash = useRef<string | null>(null);
  useEffect(() => {
    if (route.name !== 'settings') lastRoute.current = route;
  }, [route]);
  const viewRoute = route.name === 'settings' ? lastRoute.current : route;
  const routeSessionId = viewRoute.name === 'session' ? viewRoute.id : null;

  useEffect(() => {
    const onHashChange = (): void => setRoute(parseRoute(window.location.hash));
    window.addEventListener('hashchange', onHashChange);
    return () => {
      window.removeEventListener('hashchange', onHashChange);
    };
  }, []);

  const api = useMemo(
    () =>
      new AgentEvolutionClient(
        baseUrl === undefined
          ? { token, onError: noteApiFailure }
          : { token, baseUrl, onError: noteApiFailure },
      ),
    [token, baseUrl],
  );

  // 左栏版本号与设置页「关于」读的是同一条 /healthz。读不到就保持空串，Sidebar
  // 会画「—」；这里不编版本，也不阻塞任何路由。
  const [version, setVersion] = useState('');
  useEffect(() => {
    let live = true;
    fetchHealth(api.baseUrl).then(
      (health) => {
        if (live) setVersion(health.version);
      },
      () => {
        if (live) setVersion('');
      },
    );
    return () => {
      live = false;
    };
  }, [api]);

  // One terminal per session, owned here: the terminal tab and the compact
  // drawer under the diff must share one socket and one log.
  const terminalStore = useMemo(
    () => (routeSessionId === null ? null : new TerminalStore({ sessionId: routeSessionId })),
    [routeSessionId],
  );
  useEffect(() => {
    if (terminalStore === null) return;
    return () => {
      terminalStore.stop();
    };
  }, [terminalStore]);

  // One catalog store for the whole app: the cards on the new-session page and
  // the picker in a session header have to agree about what this server offers,
  // and one read answers both. The module-level client is pointed at this api so
  // the store uses the same token and base URL as everything else.
  const workbenches = useMemo(() => new WorkbenchesStore(), []);
  const wb = useSyncExternalStore(
    workbenches.subscribe,
    workbenches.getSnapshot,
    workbenches.getSnapshot,
  );
  useEffect(() => {
    setWorkbenchesClient(api);
    workbenches.start();
    return () => {
      setWorkbenchesClient(null);
    };
  }, [api, workbenches]);

  const open = useCallback((id: string) => {
    window.location.hash = '#/s/' + encodeURIComponent(id);
  }, []);
  const back = useCallback(() => {
    window.location.hash = '#/';
  }, []);
  const settings = useCallback(() => {
    const here = window.location.hash;
    settingsReturnHash.current = here === '#/settings' ? null : here;
    window.location.hash = '#/settings';
  }, []);
  const closeSettings = useCallback(() => {
    const previous = settingsReturnHash.current;
    settingsReturnHash.current = null;
    window.location.hash = previous ?? '#/';
  }, []);

  // The sidebar's session list. A counter drops answers that arrive out of
  // order: creating a session refreshes the list while the mount read may still
  // be in flight, and the older page must not overwrite the newer one.
  const [sessions, setSessions] = useState<SessionSummary[]>([]);
  const [sessionsLoading, setSessionsLoading] = useState(true);
  const [sessionsError, setSessionsError] = useState<string | null>(null);
  const [nextCursor, setNextCursor] = useState<string | null>(null);
  const [loadingMore, setLoadingMore] = useState(false);
  const loadSeq = useRef(0);
  const reloadSessions = useCallback(() => {
    const mine = (loadSeq.current += 1);
    setSessionsLoading(true);
    api.listSessions({ limit: 50 }).then(
      (page) => {
        if (mine !== loadSeq.current) return;
        setSessions(page.sessions);
        setNextCursor(page.nextCursor === undefined || page.nextCursor === '' ? null : page.nextCursor);
        setSessionsError(null);
        setSessionsLoading(false);
      },
      (error: unknown) => {
        if (mine !== loadSeq.current) return;
        setSessionsError(error instanceof Error ? error.message : String(error));
        setSessionsLoading(false);
      },
    );
  }, [api]);
  const loadMoreSessions = useCallback(() => {
    if (nextCursor === null || loadingMore) return;
    const mine = loadSeq.current;
    setLoadingMore(true);
    api.listSessions({ cursor: nextCursor, limit: 50 }).then(
      (page) => {
        if (mine !== loadSeq.current) return;
        setSessions((current) => {
          const seen = new Set(current.map((session) => session.id));
          return [...current, ...page.sessions.filter((session) => !seen.has(session.id))];
        });
        setNextCursor(page.nextCursor === undefined || page.nextCursor === '' ? null : page.nextCursor);
        setLoadingMore(false);
      },
      (error: unknown) => {
        if (mine !== loadSeq.current) return;
        setSessionsError(error instanceof Error ? error.message : String(error));
        setLoadingMore(false);
      },
    );
  }, [api, nextCursor, loadingMore]);

  useEffect(() => {
    reloadSessions();
  }, [reloadSessions, route]);

  // A list that only reloads on navigation hides the one thing this column is
  // for: work changing while the reader is looking at something else. Polling
  // stops while the tab is hidden, and an approval badge disappears on the next
  // poll after the decision lands — no separate invalidation channel required.
  useEffect(() => {
    const tick = (): void => {
      if (document.visibilityState === 'visible') reloadSessions();
    };
    const timer = window.setInterval(tick, 20_000);
    const onVisibility = (): void => {
      if (document.visibilityState === 'visible') reloadSessions();
    };
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener('visibilitychange', onVisibility);
    };
  }, [reloadSessions]);

  // Pins are a browser preference; the log never learns about them.
  const [pins, setPins] = useState<ReadonlySet<string>>(() => loadPins());
  const togglePin = useCallback((id: string) => {
    setPins((current) => {
      const next = new Set(current);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      savePins(next);
      return next;
    });
  }, []);

  const archiveOne = useCallback(
    (id: string) => {
      api.archiveSession(id).then(
        () => reloadSessions(),
        (error: unknown) => setSessionsError(error instanceof Error ? error.message : String(error)),
      );
    },
    [api, reloadSessions],
  );
  const archiveMany = useCallback(
    (ids: string[]) => {
      void Promise.all(ids.map((id) => api.archiveSession(id))).then(
        () => reloadSessions(),
        (error: unknown) => setSessionsError(error instanceof Error ? error.message : String(error)),
      );
    },
    [api, reloadSessions],
  );
  const deleteOne = useCallback(
    (id: string) => {
      const session = sessions.find((candidate) => candidate.id === id);
      const label = (session?.title ?? '').trim() === '' ? id : (session?.title ?? '');
      if (!window.confirm(t('删除会话「{title}」？日志会被移除，不能撤销。', { title: label }))) return;
      api.deleteSession(id).then(
        () => {
          if (routeSessionId === id) back();
          reloadSessions();
        },
        (error: unknown) => setSessionsError(error instanceof Error ? error.message : String(error)),
      );
    },
    [api, sessions, routeSessionId, back, reloadSessions],
  );

  // The tab title is the only notification channel this build has. Say the
  // number, not a dot: "2" tells the reader whether to switch now.
  const waitingCount = sessions.filter((session) => session.status === StatusAwaitingApproval).length;
  useEffect(() => {
    document.title = waitingCount > 0 ? `${String(waitingCount)} · ${t('app.title')}` : t('app.title');
  }, [waitingCount, locale]);

  // Alt+N starts a new session. Not Ctrl+N: Chrome and Edge reserve that for a
  // new browser window and a page cannot take it back, so a Ctrl+N hint would be
  // a shortcut that works in some hosts and silently does nothing in others.
  //
  // Ctrl/Cmd+K and `?` live here too. `?` is ignored while the focus is in a
  // field: a question mark in a prompt is text, not a command.
  useEffect(() => {
    const onKey = (event: KeyboardEvent): void => {
      const target = event.target;
      const typing =
        target instanceof HTMLElement &&
        (target.closest('input, textarea, select, [contenteditable="true"]') !== null ||
          target.isContentEditable);
      if ((event.ctrlKey || event.metaKey) && !event.altKey && event.key.toLowerCase() === 'k') {
        event.preventDefault();
        setShortcutsOpen(false);
        setCommandOpen((open) => !open);
        return;
      }
      if (!event.ctrlKey && !event.metaKey && !event.altKey && event.key === '?' && !typing) {
        event.preventDefault();
        setCommandOpen(false);
        setShortcutsOpen(true);
        return;
      }
      if (event.key === 'Escape' && !typing) {
        setCommandOpen(false);
        setShortcutsOpen(false);
        return;
      }
      if (!event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
      if (event.key !== 'n' && event.key !== 'N') return;
      event.preventDefault();
      back();
    };
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('keydown', onKey);
    };
  }, [back]);

  const create = useCallback(
    (request: CreateRequest) => {
      void workbenches
        .create({
          workspace: request.workspace,
          // Always named, never left to the server default: the page shows which
          // pack was picked, so the request has to say the same thing.
          workbench: request.workbench,
          // The page offers only the modes the server exposed. Empty means the
          // server did not expose the choice; omitting it keeps the process
          // default rather than inventing a mode.
          ...(request.approve.trim() === '' ? {} : { approve: request.approve.trim() }),
          ...(request.model.trim() === '' ? {} : { model: request.model.trim() }),
        })
        .then((answer) => {
          if (answer === null) return;
          reloadSessions();
          open(answer.session.id);
        });
    },
    [workbenches, reloadSessions, open],
  );

  const searchMessages = useCallback((query: string) => api.searchAll(query, 12), [api]);

  // --- frame geometry -------------------------------------------------------
  const [viewport, setViewport] = useState(() => window.innerWidth);
  useEffect(() => {
    const onResize = (): void => setViewport(window.innerWidth);
    window.addEventListener('resize', onResize);
    return () => {
      window.removeEventListener('resize', onResize);
    };
  }, []);

  const [collapsed, setCollapsed] = useState(() => window.innerWidth < SIDEBAR_AUTO_COLLAPSE);
  const [sidebarWidth, setSidebarWidth] = useState(SIDEBAR_DEFAULT);
  const [rightWidth, setRightWidth] = useState(() =>
    readRightWidth(Math.max(RIGHTBAR_MIN, Math.round(window.innerWidth * RIGHTBAR_DEFAULT_RATIO))),
  );
  // 拖拽会连续发出几十个 width；等它停 250ms 再写一次，避免每个像素都落盘。
  useEffect(() => {
    const timer = window.setTimeout(() => writeRightWidth(rightWidth), 250);
    return () => {
      window.clearTimeout(timer);
    };
  }, [rightWidth]);
  const [filesSlot, setFilesSlot] = useState<HTMLElement | null>(null);
  const [planSlot, setPlanSlot] = useState<HTMLElement | null>(null);
  const [planSummarySlot, setPlanSummarySlot] = useState<HTMLElement | null>(null);
  const [detailsSlot, setDetailsSlot] = useState<HTMLElement | null>(null);
  const [executionSlot, setExecutionSlot] = useState<HTMLElement | null>(null);
  const wide = useWideLayout();

  // Auto-collapse is applied when the window crosses the breakpoint, not on
  // every resize: above it the operator's own choice stands, and below it a
  // manual re-expand survives until the window crosses back.
  const wasNarrow = useRef<boolean | null>(null);
  useEffect(() => {
    if (viewport === 0) return;
    const narrow = viewport < SIDEBAR_AUTO_COLLAPSE;
    if (wasNarrow.current === narrow) return;
    wasNarrow.current = narrow;
    setCollapsed(narrow);
  }, [viewport]);
  // A manual collapse or re-expand is just the state; the automatic rule above
  // only fires when the window crosses the breakpoint, so the choice survives
  // every resize that stays on the same side of it.
  const onCollapsedChange = useCallback((next: boolean) => {
    setCollapsed(next);
  }, []);

  // --- 右栏停靠套件 ---------------------------------------------------------
  // 每会话一份停靠状态（开/关、当前页、全屏）。放在 App 而不是 SessionView：
  // 换会话时 SessionView 会按 key 重挂载，而「这个会话的右栏开着哪一页」要活过那次重挂载。
  const docks = useMemo(() => new DockStore(), []);
  // 操作者亲手开/关/切过的会话记在这里。DockStore.applyPack 只在第一次见到一个会话时
  // 按包开页，而「第一次」是按调用顺序算的：如果详情还没读回来人就先点了开关，
  // 那次点击就已经是选择了，包不该再把它盖回去。所以这里自己记住谁被碰过。
  const dockTouched = useRef<Set<string>>(new Set());
  const sessionId = viewRoute.name === 'session' ? viewRoute.id : '';
  const subscribeDock = useCallback((listener: () => void) => docks.subscribe(listener), [docks]);
  const readDock = useCallback(() => docks.getSnapshot(sessionId), [docks, sessionId]);
  const dock = useSyncExternalStore(subscribeDock, readDock, readDock);

  // 宽屏的右栏状态由 DockStore 记住；窄屏的滑出层是一次本地决定，不写进
  // 持久化状态。否则在手机上打开过一次，回到宽屏或下次进来都会自己弹开。
  // 挂载是另一件事：第一次打开之前不挂载右栏，避免窄屏首屏白跑一个 Monaco。
  const [compactDockOpen, setCompactDockOpen] = useState(false);
  const [dockMounted, setDockMounted] = useState(wide);
  useEffect(() => {
    setCompactDockOpen(false);
    setDockMounted(wide);
  }, [sessionId]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => {
    if (wide) setDockMounted(true);
  }, [wide]);

  // 会话列表里没有 workbench 字段，详情读回来才知道它跑在哪个包下，所以由 SessionView 报上来。
  // 报上来之后才按包的 dock 自动开页——这是「声明」而不是「猜测」：coding 声明 files，
  // writing 声明 manuscript；general 声明 none，桌面端就保持收起，对话优先。
  const [allowedTabs, setAllowedTabs] = useState<readonly DockTab[]>([
    'files',
    'plan',
    'execution',
    'terminal',
    'browser',
  ]);
  // 包详情回来之前，持久化恢复的页签可能不在上面那组默认页里（写作包的「手稿」）。
  // 先把当前页临时放回列表，等包真正报上来再按它收敛；否则 DockPanel 的纠偏会
  // 在包到达前把读者存的页签改成「工作区」，持久化等于没做。
  const [knownSession, setKnownSession] = useState<string | null>(null);
  const onWorkbenchKnown = useCallback(
    (slug: string | null) => {
      if (sessionId === '' || slug === null) return;
      const pack = workbenches.bySlug(slug);
      if (pack === null || pack === undefined) return;
      setKnownSession(sessionId);
      const tabs = pack.tabs.filter((tab): tab is DockTab =>
        KNOWN_DOCK_TABS.includes(tab as DockTab),
      );
      const declared = tabs.length > 0 ? tabs : (['files'] as const);
      // 计划与浏览器不依赖包声明：计划读会话日志，浏览器是读者的预览面。
      setAllowedTabs(withGlobalDockTabs(declared));
      if (!dockTouched.current.has(sessionId)) {
        // 对话优先：声明了 dock 的包按它开；声明 none 的包（general）保持
        // 收起，右栏只在读者点工作区/文件/终端/改动时按需展开。以前的
        // 「空文件树也比收起更诚实」会让一个空右栏占掉一半宽度，把对话
        // 挤成窄栏；这里不再替读者做那个决定。
        docks.applyPack(sessionId, pack);
      }
    },
    [sessionId, workbenches, docks],
  );

  // 包到达前，把持久化恢复的当前页临时并入可见集合；包一到就回到它声明的顺序，
  // 此时若当前页仍不在声明里，DockPanel 的纠偏才会生效。knownSession 按会话 id
  // 比较，换会话时立即回到「未知道」，不需要额外的 reset effect。
  const tabsForPanel = useMemo(() => {
    if (sessionId === '' || knownSession === sessionId) return allowedTabs;
    if (allowedTabs.includes(dock.active)) return allowedTabs;
    return [...allowedTabs, dock.active];
  }, [allowedTabs, dock.active, knownSession, sessionId]);

  // 右列是一条轨道不是一个盒子：会话路由下它一直渲染，轨道 0px 宽时里面的 portal 目标
  // 也还挂着。卸载它会把每个打开的编辑器标签和未保存的草稿一起扔掉。窄屏则等到
  // 第一次打开再挂载：滑出层收起时仍然保留里面的草稿。
  const dockOpen = viewRoute.name === 'session' && (wide ? dock.open : compactDockOpen);
  const dockOverlay = viewRoute.name === 'session' && !wide;
  const dockVisible = dockOpen;
  const effectiveRight = wide && dockOpen ? rightWidth : 0;
  const closeRight = useCallback(() => {
    if (sessionId === '') return;
    dockTouched.current.add(sessionId);
    if (!wide) {
      setCompactDockOpen(false);
      return;
    }
    // 收起右栏时顺带退出全屏：否则下一次打开会直接占满整个窗口，
    // 而且持久化只记 open / active，不该让一个瞬态状态活成默认。
    if (dock.fullscreen) docks.setFullscreen(sessionId, false);
    docks.setOpen(sessionId, false);
  }, [docks, sessionId, dock.fullscreen, wide]);
  const toggleRight = useCallback(() => {
    if (sessionId === '') return;
    dockTouched.current.add(sessionId);
    if (!wide) {
      setDockMounted(true);
      setCompactDockOpen((open) => !open);
      return;
    }
    const next = !dock.open;
    // 收起右栏时顺带退出全屏：否则下一次打开会直接占满整个窗口，
    // 而且持久化只记 open / active，不该让一个瞬态状态活成默认。
    if (!next && dock.fullscreen) docks.setFullscreen(sessionId, false);
    docks.setOpen(sessionId, next);
  }, [docks, sessionId, dock.open, dock.fullscreen, wide]);

  const toggleSidebar = useCallback(() => {
    onCollapsedChange(!collapsed);
  }, [onCollapsedChange, collapsed]);

  const openPlanPanel = useCallback(() => {
    if (sessionId === '') return;
    dockTouched.current.add(sessionId);
    if (wide) {
      docks.setOpen(sessionId, true);
    } else {
      setDockMounted(true);
      setCompactDockOpen(true);
    }
    docks.setActive(sessionId, 'plan');
    // The strip disappears with the switch; put focus on the tab it opened
    // instead of dropping it on <body>.
    window.setTimeout(() => {
      document.getElementById('dock-tab-plan')?.focus();
    }, 0);
  }, [docks, sessionId, wide]);

  // 会话头「详情」是这组面板的新入口：它不再蹲在对话底部，而是右栏的一页。
  // 窄屏走滑出层，宽屏就展开轨道；焦点落在页签上，不丢在 body。
  const openDetailsPanel = useCallback(() => {
    if (sessionId === '') return;
    dockTouched.current.add(sessionId);
    if (wide) {
      docks.setOpen(sessionId, true);
    } else {
      setDockMounted(true);
      setCompactDockOpen(true);
    }
    docks.setActive(sessionId, 'details');
    window.setTimeout(() => {
      document.getElementById('dock-tab-details')?.focus();
    }, 0);
  }, [docks, sessionId, wide]);

  const openChangesPanel = useCallback(() => {
    if (sessionId === '') return;
    // The reader asked for the per-turn list from the chat footer: open the
    // track if it was closed and make sure the files page is the one that will
    // carry it. Workbench itself switches the centre pane to the per-turn view
    // on the request counter.
    dockTouched.current.add(sessionId);
    if (wide) {
      docks.setOpen(sessionId, true);
    } else {
      setDockMounted(true);
      setCompactDockOpen(true);
    }
    docks.setActive(sessionId, 'files');
  }, [docks, sessionId, wide]);

  const loadArtifact = useCallback((path: string) => readFile(sessionId, path), [sessionId]);

  const workspaces = useMemo(() => {
    const seen: string[] = [];
    for (const session of sessions) {
      if (session.workspace !== '' && !seen.includes(session.workspace)) seen.push(session.workspace);
    }
    return seen;
  }, [sessions]);
  // The page preselects general because that is the documented process default
  // (docs/15-workbenches.md). It is a starting choice, not a claim about the
  // server: the create request always names the pack the operator picked.
  const defaultSlug = wb.packs.some((pack) => pack.slug === 'general')
    ? 'general'
    : (wb.packs[0]?.slug ?? '');

  // 预览壳自绘整页（position: fixed + 自己的 .app），不能再被 AppFrame 的三栏
  // 包一层：那会在它周围多出一条侧栏轨道。它走一条提前返回的分支，其余路由不变。
  if (route.name === 'morrow') {
    return (
      <Suspense fallback={<div className="morrow-loading" role="status">{t('ui.e4ff85b198')}</div>}>
        <MorrowPreviewPage
          onLeave={back}
          onOpenSettings={settings}
        />
      </Suspense>
    );
  }

  return (
    <div className="app">
      {token === '' && (
        <p className="banner banner-warn" role="status">{t('ui.e4ff85b198')}<code>?token=&lt;token&gt;</code>{t('ui.a607085841')}</p>
      )}
      <div className="app-frame">
        <AppFrame
          key={locale}
          collapsed={collapsed}
          onCollapsedChange={onCollapsedChange}
          sidebarWidth={sidebarWidth}
          onSidebarWidthChange={setSidebarWidth}
          rightWidth={effectiveRight}
          onRightWidthChange={setRightWidth}
          rightFullscreen={viewRoute.name === 'session' && dock.fullscreen}
          rightOverlay={dockOverlay}
          rightOverlayOpen={dockOpen}
          onRightOverlayClose={closeRight}
          sidebar={
            <Sidebar
              collapsed={collapsed}
              sessions={sessions}
              activeId={viewRoute.name === 'session' ? viewRoute.id : null}
              loading={sessionsLoading}
              error={sessionsError}
              onOpen={open}
              onNew={back}
              onSettings={settings}
              onRetry={reloadSessions}
              onToggleCollapsed={() => onCollapsedChange(!collapsed)}
              version={version}
              pins={pins}
              onTogglePin={togglePin}
              onArchive={archiveOne}
              onArchiveMany={archiveMany}
              onDelete={deleteOne}
              hasMore={nextCursor !== null}
              loadingMore={loadingMore}
              onLoadMore={loadMoreSessions}
            />
          }
          right={
            viewRoute.name === 'session' && dockMounted ? (
              <DockPanel
                sessionId={viewRoute.id}
                tabs={tabsForPanel}
                active={dock.active}
                overlay={!wide}
                onActiveChange={(next) => {
                  dockTouched.current.add(viewRoute.id);
                  docks.setActive(viewRoute.id, next);
                }}
                fullscreen={dock.fullscreen}
                onFullscreenChange={(next) => {
                  dockTouched.current.add(viewRoute.id);
                  docks.setFullscreen(viewRoute.id, next);
                }}
                onClose={closeRight}
                files={<div className="dock-files-slot" ref={setFilesSlot} />}
                plan={<div className="dock-plan-slot" ref={setPlanSlot} />}
                presents={
                  <Presents
                    load={() => api.presents()}
                    workspace={
                      sessions.find((session) => session.id === viewRoute.id)?.workspace ?? undefined
                    }
                    loadFile={loadArtifact}
                    onOpen={(path) => {
                      dockTouched.current.add(viewRoute.id);
                      docks.setOpen(viewRoute.id, true);
                      docks.setActive(viewRoute.id, 'files');
                      return openInWorkbench({ sessionId: viewRoute.id, path });
                    }}
                  />
                }
                details={<div className="dock-details-slot" ref={setDetailsSlot} />}
                execution={<div className="dock-execution-slot" ref={setExecutionSlot} />}
                planSummary={<div className="dock-plan-summary-slot" ref={setPlanSummarySlot} />}
                // 两个都按会话 id 加 key：它们各自持有 WS 连接与 store，换会话必须重挂载，
                // 否则新会话会接着用上一个会话的终端和手稿目录。
                terminal={
                  <TerminalPanel
                    key={viewRoute.id}
                    sessionId={viewRoute.id}
                    {...(terminalStore === null ? {} : { store: terminalStore })}
                  />
                }
                manuscript={<ManuscriptPage key={viewRoute.id} sessionId={viewRoute.id} />}
                browser={<BrowserPanel key={viewRoute.id} sessionId={viewRoute.id} />}
              />
            ) : null
          }
        >
          {viewRoute.name === 'session' ? (
            <SessionView
              key={viewRoute.id}
              api={api}
              sessionId={viewRoute.id}
              token={token}
              {...(baseUrl === undefined ? {} : { baseUrl })}
              onBack={back}
              onForked={open}
              workbenches={workbenches}
              rightOpen={dockVisible}
              onToggleRight={toggleRight}
              filesSlot={filesSlot}
              {...(terminalStore === null ? {} : { terminalStore })}
              planSlot={planSlot}
              planSummarySlot={planSummarySlot}
              detailsSlot={detailsSlot}
              executionSlot={executionSlot}
              onOpenDetails={openDetailsPanel}
              onOpenPlan={openPlanPanel}
              onOpenChanges={openChangesPanel}
              onWorkbenchKnown={onWorkbenchKnown}
            />
          ) : (
            <NewSessionPage
              packs={wb.packs}
              approvals={wb.approvals}
              defaultApprove={wb.defaultApprove}
              loading={wb.loading}
              error={wb.error}
              creating={wb.creating}
              createError={wb.createError}
              workspaces={workspaces}
              defaultSlug={defaultSlug}
              onCreate={create}
              onRetry={() => workbenches.refresh()}
            />
          )}
        </AppFrame>
      </div>
      {route.name === 'settings' ? (
        // fallback 不能借用 settings-* 的类：settings.css 跟着组件一起在动态 chunk 里，
        // 首帧它还没到，那样会先画出一个没有遮罩的裸边框，然后被真正的弹窗顶掉——正好
        // 是一次闪。这里复用首屏已有的 .approval-backdrop（同一个 --scrim 遮罩、同样铺满
        // 窗口）与 .muted 说明字：读者看到的是遮罩先落、对话框随后放上去，没有空白帧。
        <Suspense
          fallback={
            <div className="approval-backdrop" role="status">
              <p className="muted">{t('ui.f950213ab7')}</p>
            </div>
          }
        >
          <SettingsPageLazy
            packs={wb.packs}
            packsError={wb.loaded ? null : wb.error}
            onRetryPacks={() => workbenches.refresh()}
            onBack={closeSettings}
          />
        </Suspense>
      ) : null}
      <QuotaNoticeHost
        useNotice={useQuotaNotice}
        dismissNotice={dismissNotice}
        keepNoticeOpen={keepNoticeOpen}
        renderSlotChain={(_key, _owner, options) => options.fallback}
        t={t}
      />
      {commandOpen ? (
        <Suspense fallback={null}>
          <CommandPaletteLazy
            open
            sessions={sessions}
            activeId={routeSessionId}
            onClose={() => setCommandOpen(false)}
            onOpenSession={open}
            onNew={back}
            onSettings={settings}
            onToggleSidebar={toggleSidebar}
            onOpenPlan={openPlanPanel}
            onOpenChanges={openChangesPanel}
            onOpenShortcuts={() => setShortcutsOpen(true)}
            searchAll={searchMessages}
          />
        </Suspense>
      ) : null}
      {shortcutsOpen ? (
        <Suspense fallback={null}>
          <ShortcutsDialogLazy open onClose={() => setShortcutsOpen(false)} />
        </Suspense>
      ) : null}
    </div>
  );
}