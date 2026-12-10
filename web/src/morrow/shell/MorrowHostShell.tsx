// React 宿主壳：固定左栏/中列 + 可停靠的右栏与底栏。
//
// 这不是 MorrowShell 的换皮。MorrowShell 的右栏一次只画一个视图，视图之间
// 只能通过导航切换；这里把面板变成可拖动的标签，右栏和底栏都能接收，布局
// 与尺寸写 localStorage。左栏会话与中列对话保留固定轨道：它们承载路由和
// 输入焦点，跟着标签跑会把「现在在看哪个会话」变成布局状态。
//
// 面板内容全部复用已有组件；宿主只负责 chrome（标签、拖拽、尺寸、预设、
// 面板菜单）。面板自己的标题栏在宿主里隐藏，避免一个面板两条标题。
import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { CSSProperties, DragEvent as ReactDragEvent, JSX, PointerEvent as ReactPointerEvent } from 'react';
import { MorrowTitlebar } from './MorrowTitlebar';
import { MorrowSidebar } from './MorrowSidebar';
import { MorrowPalette } from './MorrowPalette';
import { MorrowConversation } from '../conversation/MorrowConversation';
import { MorrowComposer } from '../conversation/MorrowComposer';
import type { ProviderCatalog } from '../../api/providers/models';
import type { ModelSwitchReply, ProviderEffortReply } from '../../api/providers/providers';
import { MorrowGit } from '../workspace/MorrowGit';
import { MorrowProjects } from '../workspace/MorrowProjects';
import { MorrowSearch } from '../workspace/MorrowSearch';
import { MorrowCheckpoints } from '../workspace/MorrowCheckpoints';
import { MorrowTerminal } from '../workspace/MorrowTerminal';
import { MorrowPresents } from '../delivery/MorrowPresents';
import { MorrowTodos } from '../work/MorrowTodos';
import { MorrowProgress } from '../work/MorrowProgress';
import { MorrowGoal } from '../work/MorrowGoal';
import { MorrowBoards } from '../work/MorrowBoards';
import { MorrowSkills } from '../work/MorrowSkills';
import { MorrowSuperAgent } from '../work/MorrowSuperAgent';
import { MorrowMemory } from '../memory/MorrowMemory';
import { MorrowSchedules } from '../memory/MorrowSchedules';
import { MorrowFind } from './MorrowFind';
import { MorrowHostDetails } from './MorrowHostDetails';
import { PlanPanel, PlanStrip } from '../../components/goals/PlanPanel';
import type { MorrowShellModel } from '../shared/types';
import {
  HOST_PANEL_IDS,
  HOST_PANELS,
  HOST_PRESET_LABEL_KEYS,
  HOST_PRESET_ORDER,
  HOST_SIZE_LIMITS,
  applyHostPreset,
  clampHostSize,
  closeHostPanel,
  defaultHostLayout,
  loadHostLayout,
  moveHostPanel,
  openHostPanel,
  saveHostLayout,
  serializeHostLayout,
  setHostActive,
  setHostDockOpen,
  setHostSizes,
  type HostDock,
  type HostLayoutState,
  type HostPanelId,
  type HostPreset,
  type WorkspaceHostApi,
} from './morrowHostLayout';
import type { ApprovalDecision, PendingApproval } from '../../api/core/types';
import { ApprovalDialog } from '../../components/session/approvals/ApprovalDialog';
import { RetryTurnBanner } from '../../components/session/RetryTurnBanner';
import { ErrorBanner } from '../../components/ui/ErrorBanner';
import type { FailedTurn } from '../../state/session/retryTurn';
import { t as ui } from '../../i18n';
import './morrow-host.css';

/**
 * 文件工作台按需加载：宿主首屏不该为 Monaco 和文件树付一份 eager 预算。
 * `Workbench` 是命名导出，lazy 需要 default，所以这里包一层。
 */
const LazyWorkbench = lazy(async () => {
  const module = await import('../../components/ide/Workbench');
  return { default: module.Workbench };
});

/** 文件面板的空态：没有会话时，编辑器没有可读的根目录。 */
function HostFilesEmpty(): JSX.Element {
  return (
    <div className="mo-host-files-empty">
      <p className="mo-host-files-empty-title">{ui('morrow.host.files.empty')}</p>
      <p className="mo-host-files-empty-note">{ui('morrow.host.files.emptyNote')}</p>
    </div>
  );
}

/** 宿主对话列里的失败回合收尾条；状态由 MorrowHostPage 持有。 */
export interface HostRetryPrompt {
  target: FailedTurn;
  busy: 'continue' | 'retry' | null;
  onContinue: () => void;
  onRetry: () => void;
  onAbandon: () => void;
}

export interface MorrowHostShellProps {
  model: MorrowShellModel;
  onNewSession: () => void;
  onOpenSession: (id: string) => void;
  onOpenSettings: () => void;
  onLeave: () => void;
  onSend: (text: string) => Promise<boolean>;
  /** 宿主输入区的附件与计划位；demo 只有 onSend。 */
  onSendRich?: (
    text: string,
    attachments: readonly import('../../api/core/client').OutgoingAttachment[],
    plan: boolean,
  ) => Promise<boolean>;
  /** Live upstream catalogue for the composer's model picker. Omitted in demo. */
  modelOptions?: () => Promise<ProviderCatalog>;
  /** Switch the running model; the next turn uses it without a restart. */
  onSelectModel?: (model: string) => Promise<ModelSwitchReply>;
  /** The reasoning level in force; empty means provider default. */
  effort?: string;
  /** Whether the running line's wire has a reasoning-effort field. */
  effortSupported?: boolean;
  /** Change the reasoning level for the next turn; omitted in demo. */
  onSelectEffort?: (level: string) => Promise<ProviderEffortReply>;
  onStop: () => Promise<boolean>;
  /** 真实会话的待审批；demo 不传，宿主仍能独立渲染。 */
  pendingApproval?: PendingApproval | null;
  onDecideApproval?: (decision: ApprovalDecision, note?: string) => Promise<unknown> | void;
  /** 真实会话的失败回合；demo 不传，宿主仍能独立渲染。 */
  retryPrompt?: HostRetryPrompt | null;
  /** 发送 / 重试 / 停止等动作的失败；不是日志里的回合错误。 */
  actionError?: string | null;
  onDismissActionError?: () => void;
  onRenameSession: (id: string, title: string) => void;
  onArchiveSession: (id: string) => void;
  onDeleteSession: (id: string) => void;
}

const MOBILE_QUERY = '(max-width: 1023px)';
const DRAG_MIME = 'application/x-agent-evolution-host-panel';

function readCompact(): boolean {
  if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return false;
  return window.matchMedia(MOBILE_QUERY).matches;
}

function browserStorage(): Pick<Storage, 'getItem' | 'setItem'> | null {
  if (typeof window === 'undefined') return null;
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

function panelLabel(id: HostPanelId): string {
  const meta = HOST_PANELS.find((panel) => panel.id === id);
  return meta === undefined ? id : ui(meta.labelKey);
}

function panelGlyph(id: HostPanelId): string {
  return HOST_PANELS.find((panel) => panel.id === id)?.glyph ?? '·';
}

function presetLabel(preset: HostLayoutState['preset']): string {
  return preset === 'custom' ? ui('morrow.host.custom') : ui(HOST_PRESET_LABEL_KEYS[preset]);
}

/**
 * 面板内容。每个分支只负责把已有组件接上；关闭动作回到宿主的 closePanel，
 * 因为面板自己的标题栏在宿主里被隐藏了，关闭入口只剩标签上的 ×。
 */
function panelContent(
  id: HostPanelId,
  model: MorrowShellModel,
  close: (id: HostPanelId) => void,
): JSX.Element {
  const onClose = (): void => close(id);
  switch (id) {
    case 'files':
      if (model.activeSessionId === null) return <HostFilesEmpty />;
      return (
        <Suspense
          fallback={(
            <div className="mo-host-files-empty">
              <p className="mo-host-files-empty-title">{ui('morrow.host.files.loading')}</p>
            </div>
          )}
        >
          <div className="mo-host-files">
            <LazyWorkbench
              dock
              compact={false}
              sessionId={model.activeSessionId}
              connecting={model.status === 'connecting'}
              needsResync={model.status === 'resync'}
              turnChanges={model.turnChanges ?? []}
              agentWrite={model.agentWrite ?? null}
            />
          </div>
        </Suspense>
      );
    case 'plan':
      return (
        <div className="mo-host-planpanel">
          <PlanPanel plan={model.planDetail ?? null} />
        </div>
      );
    case 'details':
      return (
        <MorrowHostDetails
          sessionId={model.activeSessionId}
          toolNames={model.toolNames ?? []}
        />
      );
    case 'git':
      return <MorrowGit model={model} onClose={onClose} />;
    case 'projects':
      return <MorrowProjects model={model} onClose={onClose} />;
    case 'search':
      return <MorrowSearch model={model} onClose={onClose} />;
    case 'presents':
      return <MorrowPresents presents={model.presents} onClose={onClose} />;
    case 'todos':
      return <MorrowTodos model={model} onClose={onClose} />;
    case 'progress':
      return <MorrowProgress sessionId={model.activeSessionId} onClose={onClose} />;
    case 'checkpoints':
      return <MorrowCheckpoints model={model} onClose={onClose} />;
    case 'memory':
      return <MorrowMemory workspace={model.workspace} onClose={onClose} />;
    case 'schedules':
      return <MorrowSchedules schedules={model.schedules} onClose={onClose} />;
    case 'boards':
      return <MorrowBoards boards={model.boards} onClose={onClose} />;
    case 'skills':
      return <MorrowSkills onClose={onClose} />;
    case 'goal':
      return <MorrowGoal model={model} onClose={onClose} />;
    case 'find':
      return <MorrowFind model={model} onClose={onClose} />;
    case 'superagent':
      return <MorrowSuperAgent sessionId={model.activeSessionId} onClose={onClose} />;
    case 'terminal':
      return <MorrowTerminal model={model} onClose={onClose} />;
  }
}

function DockTabs({
  dock,
  ids,
  active,
  onActivate,
  onClose,
  onDragStart,
  onDragEnd,
  onDrop,
  onDragOver,
  onMenu,
}: {
  dock: HostDock;
  ids: readonly HostPanelId[];
  active: HostPanelId | null;
  onActivate: (id: HostPanelId) => void;
  onClose: (id: HostPanelId) => void;
  onDragStart: (event: ReactDragEvent<HTMLElement>, id: HostPanelId) => void;
  onDragEnd: () => void;
  onDrop: (event: ReactDragEvent<HTMLElement>, dock: HostDock, before: HostPanelId | null) => void;
  onDragOver: (event: ReactDragEvent<HTMLElement>) => void;
  onMenu: () => void;
}): JSX.Element {
  return (
    <div
      className="mo-host-tabs"
      role="tablist"
      aria-label={ui('morrow.host.panel')}
      onDragOver={onDragOver}
      onDrop={(event) => onDrop(event, dock, null)}
    >
      {ids.map((id) => {
        const selected = id === active;
        return (
          <button
            key={id}
            type="button"
            role="tab"
            className={'mo-host-tab' + (selected ? ' is-active' : '')}
            aria-selected={selected}
            title={ui('morrow.host.dragHint')}
            draggable
            onDragStart={(event) => onDragStart(event, id)}
            onDragEnd={onDragEnd}
            onDragOver={onDragOver}
            onDrop={(event) => {
              event.stopPropagation();
              onDrop(event, dock, id);
            }}
            onClick={() => onActivate(id)}
          >
            <span className="mo-host-tab-glyph" aria-hidden="true">{panelGlyph(id)}</span>
            <span className="mo-host-tab-label mo-truncate">{panelLabel(id)}</span>
            <span
              className="mo-host-tab-close"
              role="button"
              tabIndex={-1}
              aria-label={ui('morrow.host.close')}
              title={ui('morrow.host.close')}
              onClick={(event) => {
                event.stopPropagation();
                onClose(id);
              }}
            >
              ×
            </span>
          </button>
        );
      })}
      <button
        type="button"
        className="mo-host-tab-add"
        aria-label={ui('morrow.host.menu')}
        title={ui('morrow.host.menu')}
        onClick={onMenu}
      >
        +
      </button>
    </div>
  );
}

export function MorrowHostShell({
  model,
  onNewSession,
  onOpenSession,
  onOpenSettings,
  onLeave,
  onSend,
  onSendRich,
  modelOptions,
  onSelectModel,
  effort = '',
  effortSupported = false,
  onSelectEffort,
  onStop,
  pendingApproval = null,
  onDecideApproval,
  retryPrompt = null,
  actionError = null,
  onDismissActionError,
  onRenameSession,
  onArchiveSession,
  onDeleteSession,
}: MorrowHostShellProps): JSX.Element {
  const storage = useMemo(browserStorage, []);
  const [layout, setLayoutState] = useState<HostLayoutState>(() => loadHostLayout(storage));
  // 布局命令可能在同一帧里连续发出（页面脚本、拖拽、菜单都算）。用 ref 先记下
  // 计算后的状态，getState 才不会读到上一帧；React 的 setState 仍然只用于渲染。
  const layoutRef = useRef(layout);
  const commitLayout = useCallback((update: (current: HostLayoutState) => HostLayoutState) => {
    const next = update(layoutRef.current);
    layoutRef.current = next;
    setLayoutState(next);
  }, []);
  const [compact, setCompact] = useState(readCompact);
  const [sidebarOpen, setSidebarOpen] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const [menuQuery, setMenuQuery] = useState('');
  const [layoutCopied, setLayoutCopied] = useState(false);
  const [mobilePanel, setMobilePanel] = useState<HostPanelId | null>(null);
  const [query, setQuery] = useState('');
  const [draft, setDraft] = useState('');
  const [dragging, setDragging] = useState<HostPanelId | null>(null);
  const [visited, setVisited] = useState<ReadonlySet<HostPanelId>>(() => {
    const initial = new Set<HostPanelId>();
    if (layout.activeRight !== null) initial.add(layout.activeRight);
    if (layout.activeBottom !== null) initial.add(layout.activeBottom);
    return initial;
  });
  const searchRef = useRef<HTMLInputElement | null>(null);
  const bodyRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    saveHostLayout(storage, layout);
  }, [layout, storage]);

  // 宿主命令面：页面脚本、agent 和以后的 command bus 都从这里改布局，
  // 不直接碰 .mo-host DOM。方法内部只调用 morrowHostLayout 的纯函数，
  // 所以同样的命令在测试里也能复现。
  const hostApi = useMemo<WorkspaceHostApi>(() => ({
    getState: () => ({
      ...layoutRef.current,
      right: [...layoutRef.current.right],
      bottom: [...layoutRef.current.bottom],
      sizes: { ...layoutRef.current.sizes },
    }),
    panels: () => HOST_PANELS,
    applyPreset: (preset) => commitLayout((current) => applyHostPreset(current, preset)),
    openPanel: (id, dock) => {
      commitLayout((current) => {
        const opened = current.right.includes(id) || current.bottom.includes(id)
          ? current
          : openHostPanel(current, id);
        return dock === undefined ? opened : moveHostPanel(opened, id, dock);
      });
      // 命令面和 UI 菜单面走同一条打开路径：窄屏下也要把 sheet 拉起来，
      // 否则脚本能改布局状态，用户却看不到面板。
      if (compact) setMobilePanel(id);
    },
    closePanel: (id) => {
      commitLayout((current) => closeHostPanel(current, id));
      setMobilePanel((current) => (current === id ? null : current));
    },
    movePanel: (id, dock, before) => commitLayout((current) => moveHostPanel(current, id, dock, before)),
    setSizes: (sizes) => commitLayout((current) => setHostSizes(current, sizes)),
    reset: () => commitLayout((current) => ({ ...defaultHostLayout(), sizes: current.sizes })),
  }), [commitLayout, compact]);

  useEffect(() => {
    if (typeof window === 'undefined') return undefined;
    const target = window as Window & { workspaceHost?: WorkspaceHostApi };
    target.workspaceHost = hostApi;
    return () => {
      if (target.workspaceHost === hostApi) delete target.workspaceHost;
    };
  }, [hostApi]);

  useEffect(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return undefined;
    const media = window.matchMedia(MOBILE_QUERY);
    const onChange = (): void => setCompact(media.matches);
    media.addEventListener('change', onChange);
    return () => media.removeEventListener('change', onChange);
  }, []);

  useEffect(() => {
    if (!compact) setMobilePanel(null);
    if (!compact) setSidebarOpen(false);
  }, [compact]);

  useEffect(() => {
    if (layout.activeRight !== null) {
      setVisited((previous) => {
        if (previous.has(layout.activeRight as HostPanelId)) return previous;
        const next = new Set(previous);
        next.add(layout.activeRight as HostPanelId);
        return next;
      });
    }
    if (layout.activeBottom !== null) {
      setVisited((previous) => {
        if (previous.has(layout.activeBottom as HostPanelId)) return previous;
        const next = new Set(previous);
        next.add(layout.activeBottom as HostPanelId);
        return next;
      });
    }
  }, [layout.activeRight, layout.activeBottom]);

  useEffect(() => {
    if (!menuOpen) return undefined;
    const onKey = (event: KeyboardEvent): void => {
      if (event.key === 'Escape') setMenuOpen(false);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [menuOpen]);

  const close = useCallback((id: HostPanelId) => {
    commitLayout((current) => closeHostPanel(current, id));
    setMobilePanel((current) => (current === id ? null : current));
  }, []);

  const activate = useCallback((dock: HostDock, id: HostPanelId) => {
    commitLayout((current) => setHostActive(current, dock, id));
  }, []);

  const open = useCallback(
    (id: HostPanelId) => {
      commitLayout((current) => openHostPanel(current, id));
      setMenuOpen(false);
      setMenuQuery('');
      if (compact) setMobilePanel(id);
    },
    [compact],
  );

  const dragStart = useCallback((event: ReactDragEvent<HTMLElement>, id: HostPanelId) => {
    event.dataTransfer.effectAllowed = 'move';
    event.dataTransfer.setData(DRAG_MIME, id);
    event.dataTransfer.setData('text/plain', id);
    setDragging(id);
  }, []);

  const dragOver = useCallback((event: ReactDragEvent<HTMLElement>) => {
    event.preventDefault();
    event.dataTransfer.dropEffect = 'move';
  }, []);

  const drop = useCallback(
    (event: ReactDragEvent<HTMLElement>, dock: HostDock, before: HostPanelId | null) => {
      event.preventDefault();
      const raw = event.dataTransfer.getData(DRAG_MIME) || event.dataTransfer.getData('text/plain');
      if (!(HOST_PANEL_IDS as readonly string[]).includes(raw)) {
        setDragging(null);
        return;
      }
      const id = raw as HostPanelId;
      if (id === before) {
        setDragging(null);
        return;
      }
      commitLayout((current) => moveHostPanel(current, id, dock, before));
      setDragging(null);
    },
    [],
  );

  const applyPreset = useCallback((preset: HostPreset) => {
    commitLayout((current) => applyHostPreset(current, preset));
    setMenuOpen(false);
    setMobilePanel(null);
  }, []);

  const reset = useCallback(() => {
    commitLayout((current) => ({ ...defaultHostLayout(), sizes: current.sizes }));
    setMenuOpen(false);
    setMobilePanel(null);
  }, [commitLayout]);

  const copyLayout = useCallback(async () => {
    try {
      await navigator.clipboard.writeText(serializeHostLayout(layoutRef.current));
      setLayoutCopied(true);
      window.setTimeout(() => setLayoutCopied(false), 1600);
    } catch {
      // 剪贴板权限被拒绝时不要假装成功；状态保持原样，用户仍可手动复制。
      setLayoutCopied(false);
    }
  }, []);

  const toggleRight = useCallback(() => {
    if (compact) {
      setMobilePanel((current) => current ?? layout.right[0] ?? 'git');
      return;
    }
    commitLayout((current) => {
      if (current.right.length === 0) return openHostPanel(current, 'git');
      return setHostDockOpen(current, 'right', !current.rightOpen);
    });
  }, [compact, layout.right]);

  const toggleBottom = useCallback(() => {
    commitLayout((current) => {
      if (current.bottom.length === 0) return openHostPanel(current, 'terminal');
      return setHostDockOpen(current, 'bottom', !current.bottomOpen);
    });
  }, []);

  const beginResize = useCallback(
    (dock: HostDock | 'left', event: ReactPointerEvent<HTMLDivElement>) => {
      if (event.button !== 0) return;
      event.preventDefault();
      const body = bodyRef.current;
      if (body === null) return;
      const rect = body.getBoundingClientRect();
      const startX = event.clientX;
      const startY = event.clientY;
      const base = layout.sizes;
      const onMove = (move: PointerEvent): void => {
        if (dock === 'left') {
          const next = clampHostSize(
            base.left + (move.clientX - startX),
            HOST_SIZE_LIMITS.left.min,
            HOST_SIZE_LIMITS.left.max,
          );
          if (next > window.innerWidth - 320) return;
          commitLayout((current) => setHostSizes(current, { left: next }));
        } else if (dock === 'right') {
          const next = clampHostSize(
            base.right - (move.clientX - startX),
            HOST_SIZE_LIMITS.right.min,
            Math.min(HOST_SIZE_LIMITS.right.max, Math.max(HOST_SIZE_LIMITS.right.min, rect.width - 360)),
          );
          commitLayout((current) => setHostSizes(current, { right: next }));
        } else {
          const next = clampHostSize(
            base.bottom - (move.clientY - startY),
            HOST_SIZE_LIMITS.bottom.min,
            HOST_SIZE_LIMITS.bottom.max,
          );
          commitLayout((current) => setHostSizes(current, { bottom: next }));
        }
      };
      const finish = (): void => {
        window.removeEventListener('pointermove', onMove);
        window.removeEventListener('pointerup', finish);
        window.removeEventListener('pointercancel', finish);
        document.body.classList.remove('mo-host-resizing');
      };
      document.body.classList.add('mo-host-resizing');
      window.addEventListener('pointermove', onMove);
      window.addEventListener('pointerup', finish);
      window.addEventListener('pointercancel', finish);
    },
    [layout.sizes],
  );

  const rightActive =
    layout.activeRight !== null && layout.right.includes(layout.activeRight)
      ? layout.activeRight
      : (layout.right[0] ?? null);
  const bottomActive =
    layout.activeBottom !== null && layout.bottom.includes(layout.activeBottom)
      ? layout.activeBottom
      : (layout.bottom[0] ?? null);

  const filteredPanels = useMemo(() => {
    const needle = menuQuery.trim().toLowerCase();
    if (needle === '') return HOST_PANELS;
    return HOST_PANELS.filter((panel) => {
      const label = ui(panel.labelKey).toLowerCase();
      return label.includes(needle) || panel.id.includes(needle);
    });
  }, [menuQuery]);

  const renderPanel = useCallback(
    (id: HostPanelId): JSX.Element => panelContent(id, model, close),
    [model, close],
  );

  const renderDockBody = (dock: HostDock, ids: readonly HostPanelId[], active: HostPanelId | null): JSX.Element => (
    <div className={'mo-host-panelstage mo-host-panelstage-' + dock} onDragOver={dragOver} onDrop={(event) => drop(event, dock, null)}>
      {ids.map((id) => {
        if (id !== active && !visited.has(id)) return null;
        return (
          <div key={id} className="mo-host-panel" hidden={id !== active} data-panel={id}>
            {renderPanel(id)}
          </div>
        );
      })}
      {ids.length === 0 ? <p className="mo-host-empty">{ui('morrow.host.empty')}</p> : null}
    </div>
  );

  const gridStyle = {
    '--mo-host-left': compact ? '0px' : `${layout.sizes.left}px`,
    '--mo-host-right': compact || !layout.rightOpen || layout.right.length === 0 ? '0px' : `${layout.sizes.right}px`,
    '--mo-host-bottom': compact || !layout.bottomOpen || layout.bottom.length === 0 ? '0px' : `${layout.sizes.bottom}px`,
  } as CSSProperties;

  const rootClass = ['morrow-root', 'mo-host-root', sidebarOpen ? 'has-drawer' : ''].filter(Boolean).join(' ');

  return (
    <div className={rootClass} data-testid="host-shell">
      <div className="mo-host">
        <MorrowTitlebar
          model={model}
          onLeave={onLeave}
          onOpenSidebar={() => setSidebarOpen(true)}
          sidebarOpen={sidebarOpen}
          onToggleCanvas={toggleRight}
          rightOpen={!compact && layout.rightOpen && layout.right.length > 0}
          extraRight={
            <button
              type="button"
              className="tb-panel-toggle mo-host-mobile-only mo-host-action"
              onClick={() => setMenuOpen((value) => !value)}
              aria-expanded={menuOpen}
              aria-label={ui('morrow.host.mobile')}
              title={ui('morrow.host.mobile')}
            >
              {ui('morrow.host.mobile')}
            </button>
          }
        />
        <div className="mo-host-body" ref={bodyRef} style={gridStyle}>
          <aside className="mo-host-left" aria-label={ui('morrow.sidebar.aria')}>
            <MorrowSidebar
              model={model}
              open={sidebarOpen}
              onClose={() => setSidebarOpen(false)}
              onNewSession={onNewSession}
              onOpenSession={(id) => {
                setSidebarOpen(false);
                onOpenSession(id);
              }}
              onOpenSettings={() => {
                setSidebarOpen(false);
                onOpenSettings();
              }}
              query={query}
              onQueryChange={setQuery}
              searchRef={searchRef}
              boardCount={model.boards.length}
              onOpenBoards={() => open('boards')}
              presentCount={model.presents.length}
              onOpenPresents={() => open('presents')}
              onOpenPalette={() => setPaletteOpen(true)}
              scheduleCount={model.schedules.length}
              onOpenSchedules={() => open('schedules')}
              onRename={onRenameSession}
              onArchive={onArchiveSession}
              onDelete={onDeleteSession}
            />
          </aside>

          <div className="mo-host-center">
            <span className="star-sea-meteor star-sea-meteor-a" aria-hidden="true" />
            <span className="star-sea-meteor star-sea-meteor-b" aria-hidden="true" />
            <div className="mo-host-toolbar">
              <span className="mo-host-kicker">{ui('morrow.host.layout')}</span>
              <div className="mo-host-presets" role="group" aria-label={ui('morrow.host.layout')}>
                {HOST_PRESET_ORDER.map((preset) => (
                  <button
                    key={preset}
                    type="button"
                    className={'mo-host-preset' + (layout.preset === preset ? ' is-active' : '')}
                    onClick={() => applyPreset(preset)}
                  >
                    {ui(HOST_PRESET_LABEL_KEYS[preset])}
                  </button>
                ))}
                {layout.preset === 'custom' ? <span className="mo-host-preset is-current">{presetLabel(layout.preset)}</span> : null}
              </div>
              <span className="mo-host-spacer" />
              <button
                type="button"
                className="mo-host-action mo-host-desktop-only"
                onClick={() => setMenuOpen((value) => !value)}
                aria-expanded={menuOpen}
              >
                {ui('morrow.host.panel')}
                <span className="mo-host-count mo-mono">{layout.right.length + layout.bottom.length}</span>
              </button>
              <button
                type="button"
                className="mo-host-action mo-host-desktop-only"
                onClick={reset}
                title={ui('morrow.host.reset')}
              >
                {ui('morrow.host.reset')}
              </button>
              <span className="mo-host-dock-switches mo-host-desktop-only">
                <button
                  type="button"
                  className={'mo-host-dock-switch' + (layout.rightOpen && layout.right.length > 0 ? ' is-on' : '')}
                  onClick={toggleRight}
                  aria-pressed={layout.rightOpen && layout.right.length > 0}
                >
                  {ui('morrow.host.right')}
                </button>
                <button
                  type="button"
                  className={'mo-host-dock-switch' + (layout.bottomOpen && layout.bottom.length > 0 ? ' is-on' : '')}
                  onClick={toggleBottom}
                  aria-pressed={layout.bottomOpen && layout.bottom.length > 0}
                >
                  {ui('morrow.host.bottom')}
                </button>
              </span>
            </div>

            {menuOpen ? (
              <>
                <button
                  type="button"
                  className="mo-host-menu-scrim"
                  aria-label={ui('morrow.host.close')}
                  onClick={() => setMenuOpen(false)}
                />
                <section className="mo-host-menu" role="dialog" aria-label={ui('morrow.host.menu')}>
                  <header className="mo-host-menu-head">
                    <strong>{ui('morrow.host.menu')}</strong>
                    <span className="mo-host-menu-hint">{ui('morrow.host.dragHint')}</span>
                  </header>
                  <input
                    className="mo-host-menu-search"
                    value={menuQuery}
                    onChange={(event) => setMenuQuery(event.target.value)}
                    placeholder={ui('morrow.host.search')}
                    aria-label={ui('morrow.host.search')}
                    autoFocus
                  />
                  <div className="mo-host-menu-list">
                    {filteredPanels.map((panel) => {
                      const inRight = layout.right.includes(panel.id);
                      const inBottom = layout.bottom.includes(panel.id);
                      const opened = inRight || inBottom;
                      return (
                        <button
                          key={panel.id}
                          type="button"
                          className={'mo-host-menu-row' + (opened ? ' is-open' : '')}
                          onClick={() => open(panel.id)}
                        >
                          <span className="mo-host-menu-glyph" aria-hidden="true">{panel.glyph}</span>
                          <span className="mo-host-menu-copy">
                            <span className="mo-host-menu-label">{ui(panel.labelKey)}</span>
                            <span className="mo-host-menu-desc">
                              {opened ? ui('morrow.host.opened') : ui('morrow.host.closed')}
                              {inRight ? ' · ' + ui('morrow.host.right') : ''}
                              {inBottom ? ' · ' + ui('morrow.host.bottom') : ''}
                            </span>
                          </span>
                          <span className="mo-host-menu-state" aria-hidden="true">{opened ? '•' : '+'}</span>
                        </button>
                      );
                    })}
                    {filteredPanels.length === 0 ? <p className="mo-host-empty">{ui('morrow.host.empty')}</p> : null}
                  </div>
                  <footer className="mo-host-menu-foot">
                    <span>{ui('morrow.host.apiHint')}</span>
                    <button type="button" onClick={() => void copyLayout()}>
                      {layoutCopied ? ui('morrow.host.copied') : ui('morrow.host.copyLayout')}
                    </button>
                  </footer>
                </section>
              </>
            ) : null}

            <div className="mo-host-conversation">
              <MorrowConversation model={model} />
              {actionError !== null ? (
                <div className="mo-host-action-error" data-testid="host-action-error">
                  <ErrorBanner
                    detail={actionError}
                    action={
                      onDismissActionError === undefined
                        ? undefined
                        : { label: ui('close'), onClick: onDismissActionError }
                    }
                  />
                </div>
              ) : null}
              {retryPrompt !== null ? (
                <div className="mo-host-retry" data-testid="host-retry-turn">
                  <RetryTurnBanner
                    target={retryPrompt.target}
                    busy={retryPrompt.busy}
                    onContinue={retryPrompt.onContinue}
                    onRetry={retryPrompt.onRetry}
                    onAbandon={retryPrompt.onAbandon}
                  />
                </div>
              ) : null}
              {model.planDetail !== null && model.planDetail !== undefined ? (
                <div className="mo-host-planstrip">
                  <PlanStrip plan={model.planDetail} onOpen={() => open('plan')} />
                </div>
              ) : null}
              <div className="app-dock">
                <MorrowComposer
                  value={draft}
                  onChange={setDraft}
                  onSend={onSend}
                  onSendRich={onSendRich}
                  onLoadModels={modelOptions}
                  onSelectModel={onSelectModel}
                  effort={effort}
                  effortSupported={effortSupported}
                  onSelectEffort={onSelectEffort}
                  onStop={onStop}
                  disabled={model.composer.disabled}
                  running={model.composer.running}
                  model={model.composer.model}
                  mode={model.composer.mode}
                  permission={model.composer.permission}
                />
              </div>
            </div>
          </div>

          {!compact && layout.rightOpen && layout.right.length > 0 ? (
            <aside
              className={`mo-host-right${rightActive === 'plan' && !model.planDetail ? ' is-plan-empty' : ''}`}
              aria-label={ui('morrow.host.right')}
            >
              {rightActive === 'plan' && !model.planDetail ? (
                <span className="star-sea-meteor star-sea-meteor-c" aria-hidden="true" />
              ) : null}
              <div className="mo-host-resize mo-host-resize-left" role="separator" aria-orientation="vertical" onPointerDown={(event) => beginResize('right', event)} />
              <DockTabs
                dock="right"
                ids={layout.right}
                active={rightActive}
                onActivate={(id) => activate('right', id)}
                onClose={close}
                onDragStart={dragStart}
                onDragEnd={() => setDragging(null)}
                onDrop={drop}
                onDragOver={dragOver}
                onMenu={() => setMenuOpen(true)}
              />
              {renderDockBody('right', layout.right, rightActive)}
            </aside>
          ) : null}

          {!compact && layout.bottomOpen && layout.bottom.length > 0 ? (
            <section className="mo-host-bottom" aria-label={ui('morrow.host.bottom')}>
              <div className="mo-host-resize mo-host-resize-top" role="separator" aria-orientation="horizontal" onPointerDown={(event) => beginResize('bottom', event)} />
              <DockTabs
                dock="bottom"
                ids={layout.bottom}
                active={bottomActive}
                onActivate={(id) => activate('bottom', id)}
                onClose={close}
                onDragStart={dragStart}
                onDragEnd={() => setDragging(null)}
                onDrop={drop}
                onDragOver={dragOver}
                onMenu={() => setMenuOpen(true)}
              />
              {renderDockBody('bottom', layout.bottom, bottomActive)}
            </section>
          ) : null}

          {!compact && showLeftResize(layout) ? (
            <div className="mo-host-resize mo-host-resize-right" role="separator" aria-orientation="vertical" onPointerDown={(event) => beginResize('left', event)} />
          ) : null}
        </div>

        {pendingApproval !== null && onDecideApproval !== undefined ? (
          <ApprovalDialog
            pending={pendingApproval}
            onDecide={async (decision, note) => {
              await onDecideApproval(decision, note);
            }}
          />
        ) : null}

        {dragging !== null ? (
          <>
            <div className="mo-host-drag-hint">{ui('morrow.host.dragHint')}</div>
            <div
              className="mo-host-dropzone mo-host-dropzone-right"
              onDragOver={dragOver}
              onDrop={(event) => drop(event, 'right', null)}
            >
              {ui('morrow.host.dropRight')}
            </div>
            <div
              className="mo-host-dropzone mo-host-dropzone-bottom"
              onDragOver={dragOver}
              onDrop={(event) => drop(event, 'bottom', null)}
            >
              {ui('morrow.host.dropBottom')}
            </div>
          </>
        ) : null}

        {compact && mobilePanel !== null ? (
          <>
            <button
              type="button"
              className="mo-host-sheet-scrim"
              aria-label={ui('morrow.host.close')}
              onClick={() => setMobilePanel(null)}
            />
            <section className="mo-host-sheet" role="dialog" aria-modal="true" aria-label={panelLabel(mobilePanel)}>
              <header className="mo-host-sheet-head">
                <span className="mo-host-sheet-title">{panelLabel(mobilePanel)}</span>
                <button type="button" className="mo-host-sheet-close" onClick={() => setMobilePanel(null)} aria-label={ui('morrow.host.close')}>
                  ×
                </button>
              </header>
              <div className="mo-host-sheet-body">
                {renderPanel(mobilePanel)}
              </div>
            </section>
          </>
        ) : null}

        <MorrowPalette
          open={paletteOpen}
          sessions={model.sessions}
          activeSessionId={model.activeSessionId}
          onClose={() => setPaletteOpen(false)}
          onOpenSession={(id) => {
            setPaletteOpen(false);
            onOpenSession(id);
          }}
          onInsertCommand={(text) => setDraft(text)}
        />
        <div className="mo-host-grain" aria-hidden="true" />
      </div>
    </div>
  );
}

/** The left grip only exists when the left rail is in flow. */
function showLeftResize(layout: HostLayoutState): boolean {
  return layout.sizes.left > 0;
}
