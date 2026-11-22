// The app shell: one frame, three columns, hash routes.
//
// The shape is ported from dsh-client-ui-layout (MIT,
// @deepseek-ai/dsh-client-ui-layout 0.2.2-rc.5): a sidebar column, a centre
// column, and a right track whose occupant draws itself. What was taken, what
// was changed and why is written down in docs/16-chat-ui-port.md.
//
// A hash route is deliberate: this bundle is served from a Rust binary at '/',
// so /s/<id> would need a fallback route on the server; '#/s/<id>' does not.
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { HearthClient, captureToken } from './api/client';
import type { SessionSummary } from './api/protocol';
import { setWorkbenchesClient } from './api/workbenches';
import { AppFrame } from './components/frame/AppFrame';
import {
  RIGHTBAR_DEFAULT_RATIO,
  RIGHTBAR_MIN,
  SIDEBAR_AUTO_COLLAPSE,
  SIDEBAR_DEFAULT,
} from './components/frame/columns';
import { DockPanel, type DockTab } from './components/dock/DockPanel';
import { TerminalPanel } from './components/ide/TerminalPanel';
import { useWideLayout } from './components/ide/Workbench';
import { ManuscriptPage } from './components/manuscript/ManuscriptPage';
import { NewSessionPage, type CreateRequest } from './components/nav/NewSessionPage';
import { Sidebar } from './components/nav/Sidebar';
import { SessionView } from './components/SessionView';
import { SettingsPage } from './components/SettingsPage';
import { DockStore } from './state/dock';
import { WorkbenchesStore } from './state/workbenches';

// 停靠页的闭集。包里的 tabs 是字符串数组（数据），这里把它收敛成界面真有的三页；
// 认不出来的名字丢掉而不是画一个空面板。
const DOCK_TABS: readonly DockTab[] = ['files', 'terminal', 'manuscript'];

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

type AppRoute = NewRoute | SessionRoute | SettingsRoute;

function parseRoute(hash: string): AppRoute {
  const match = /^#\/s\/(.+)$/.exec(hash);
  if (match !== null && match[1] !== undefined && match[1] !== '') {
    return { name: 'session', id: decodeURIComponent(match[1]) };
  }
  if (hash === '#/settings') return { name: 'settings' };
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

  useEffect(() => {
    const onHashChange = (): void => setRoute(parseRoute(window.location.hash));
    window.addEventListener('hashchange', onHashChange);
    return () => {
      window.removeEventListener('hashchange', onHashChange);
    };
  }, []);

  const api = useMemo(
    () => new HearthClient(baseUrl === undefined ? { token } : { token, baseUrl }),
    [token, baseUrl],
  );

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

  // The sidebar's session list. A counter drops answers that arrive out of
  // order: creating a session refreshes the list while the mount read may still
  // be in flight, and the older page must not overwrite the newer one.
  const [sessions, setSessions] = useState<SessionSummary[]>([]);
  const [sessionsLoading, setSessionsLoading] = useState(true);
  const [sessionsError, setSessionsError] = useState<string | null>(null);
  const loadSeq = useRef(0);
  const reloadSessions = useCallback(() => {
    const mine = (loadSeq.current += 1);
    setSessionsLoading(true);
    api.listSessions().then(
      (page) => {
        if (mine !== loadSeq.current) return;
        setSessions(page.sessions);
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
  useEffect(() => {
    reloadSessions();
  }, [reloadSessions, route]);

  const open = useCallback((id: string) => {
    window.location.hash = '#/s/' + encodeURIComponent(id);
  }, []);
  const back = useCallback(() => {
    window.location.hash = '#/';
  }, []);
  const settings = useCallback(() => {
    window.location.hash = '#/settings';
  }, []);

  // Alt+N starts a new session. Not Ctrl+N: Chrome and Edge reserve that for a
  // new browser window and a page cannot take it back, so a Ctrl+N hint would be
  // a shortcut that works in some hosts and silently does nothing in others.
  useEffect(() => {
    const onKey = (event: KeyboardEvent): void => {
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
    Math.max(RIGHTBAR_MIN, Math.round(window.innerWidth * RIGHTBAR_DEFAULT_RATIO)),
  );
  const [filesSlot, setFilesSlot] = useState<HTMLElement | null>(null);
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
  const sessionId = route.name === 'session' ? route.id : '';
  const subscribeDock = useCallback((listener: () => void) => docks.subscribe(listener), [docks]);
  const readDock = useCallback(() => docks.getSnapshot(sessionId), [docks, sessionId]);
  const dock = useSyncExternalStore(subscribeDock, readDock, readDock);

  // 会话列表里没有 workbench 字段，详情读回来才知道它跑在哪个包下，所以由 SessionView 报上来。
  // 报上来之后才按包的 dock 自动开页——这是「声明」而不是「猜测」：general 的 dock 是 none，
  // 它就不该一进来就弹出一个文件树。
  const [allowedTabs, setAllowedTabs] = useState<readonly DockTab[]>(['files', 'terminal']);
  const onWorkbenchKnown = useCallback(
    (slug: string | null) => {
      if (sessionId === '' || slug === null) return;
      const pack = workbenches.bySlug(slug);
      if (pack === null || pack === undefined) return;
      const tabs = pack.tabs.filter((tab): tab is DockTab => DOCK_TABS.includes(tab as DockTab));
      setAllowedTabs(tabs.length > 0 ? tabs : ['files']);
      if (!dockTouched.current.has(sessionId)) {
        docks.applyPack(sessionId, { dock: pack.dock, tabs: pack.tabs });
      }
    },
    [sessionId, workbenches, docks],
  );

  // 右列是一条轨道不是一个盒子：会话路由下它一直渲染，轨道 0px 宽时里面的 portal 目标
  // 也还挂着。卸载它会把每个打开的编辑器标签和未保存的草稿一起扔掉。
  const dockVisible = route.name === 'session' && wide && dock.open;
  const effectiveRight = dockVisible ? rightWidth : 0;
  const toggleRight = useCallback(() => {
    if (sessionId === '') return;
    dockTouched.current.add(sessionId);
    docks.setOpen(sessionId, !dock.open);
  }, [docks, sessionId, dock.open]);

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

  return (
    <div className="app">
      {token === '' && (
        <p className="banner banner-warn" role="status">
          没有令牌：请先用 <code>?token=&lt;token&gt;</code> 打开本页面一次，或依赖服务端的
          HttpOnly Cookie。
        </p>
      )}
      <div className="app-frame">
        <AppFrame
          collapsed={collapsed}
          onCollapsedChange={onCollapsedChange}
          sidebarWidth={sidebarWidth}
          onSidebarWidthChange={setSidebarWidth}
          rightWidth={effectiveRight}
          onRightWidthChange={setRightWidth}
          rightFullscreen={route.name === 'session' && dock.fullscreen}
          sidebar={
            <Sidebar
              collapsed={collapsed}
              sessions={sessions}
              activeId={route.name === 'session' ? route.id : null}
              loading={sessionsLoading}
              error={sessionsError}
              onOpen={open}
              onNew={back}
              onSettings={settings}
              onRetry={reloadSessions}
              onToggleCollapsed={() => onCollapsedChange(!collapsed)}
              version=""
            />
          }
          right={
            route.name === 'session' ? (
              <DockPanel
                sessionId={route.id}
                tabs={allowedTabs}
                active={dock.active}
                onActiveChange={(next) => {
                  dockTouched.current.add(route.id);
                  docks.setActive(route.id, next);
                }}
                fullscreen={dock.fullscreen}
                onFullscreenChange={(next) => {
                  dockTouched.current.add(route.id);
                  docks.setFullscreen(route.id, next);
                }}
                onClose={() => {
                  dockTouched.current.add(route.id);
                  docks.setOpen(route.id, false);
                }}
                files={<div className="dock-files-slot" ref={setFilesSlot} />}
                // 两个都按会话 id 加 key：它们各自持有 WS 连接与 store，换会话必须重挂载，
                // 否则新会话会接着用上一个会话的终端和手稿目录。
                terminal={<TerminalPanel key={route.id} sessionId={route.id} />}
                manuscript={<ManuscriptPage key={route.id} sessionId={route.id} />}
              />
            ) : null
          }
        >
          {route.name === 'session' ? (
            <SessionView
              key={route.id}
              api={api}
              sessionId={route.id}
              token={token}
              {...(baseUrl === undefined ? {} : { baseUrl })}
              onBack={back}
              workbenches={workbenches}
              rightOpen={dockVisible}
              onToggleRight={toggleRight}
              filesSlot={filesSlot}
              onWorkbenchKnown={onWorkbenchKnown}
            />
          ) : route.name === 'settings' ? (
            <SettingsPage
                packs={wb.packs}
                packsError={wb.loaded ? null : wb.error}
                onRetryPacks={() => workbenches.refresh()}
                onBack={back}
              />
          ) : (
            <NewSessionPage
              packs={wb.packs}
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
    </div>
  );
}