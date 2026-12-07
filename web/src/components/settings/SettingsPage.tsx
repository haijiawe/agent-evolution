// 设置页：外观、过程可见性、模型与线路、工作台、能力、沙箱与审批、环境诊断、搜索索引、关于。
//
// 形状是设置工作台：左侧是 tablist，右侧一次只显示一节。这里没有改成路由，
// 因为设置页还没有深链需求，为它加一套 hash 规则会和 App.tsx 的路由抢所有权。
// 九节仍全部留在 DOM 里，但未选中的节带 hidden，读屏和 Tab 顺序都不会穿过它们。
//
// 三条设计约束，写在源代码里因为它们会被读者质疑：
//
//   1. 字号现在真的改像素：改一个角色就调 themeStore().setFontSize，store 落盘并
//      把 --agent-evolution-font-size-* 写到 <html>；web/src/styles/base/typography.css 里有选择器
//      读这些变量。typography.css 的覆盖范围由它自己的文件头列清单——它没有覆盖的
//      表面（大多数 11px 的次要标签）仍然写死像素，这一点在那一节里也说了出来。
//   2. 沙箱与审批这一节一个可写的控件都没有，理由画在屏幕上：一个能在界面上放宽
//      沙箱的开关绕开了启动参数与审批，那不是设置，是后门。SettingsPage.test.tsx
//      有一条测试钉住「这一节里没有任何 input/select/textarea/contenteditable」。
//   3. 读不回来的东西写「读取中…」「读不到」，不画成空态。版本来自 GET /healthz，
//      它在 404 或断网时就是「—」，绝不按协议版本号编一个。
import { useEffect, useRef, useState, useSyncExternalStore, type KeyboardEvent as ReactKeyboardEvent } from 'react';
import { AgentEvolutionClient, captureToken } from '../../api/core/client';
import { fetchHealth } from '../../api/control/health';
import type { Health, WorkbenchInfo } from '../../api/core/types';
import type { CapabilityReport } from '../../api/control/capabilities';
import type { ProviderReport } from '../../api/providers/providers';
import { preferencesStore } from '../../state/preferences/preferences';
import {
  DEFAULT_FONT_SIZES,
  FONT_ROLES,
  THEME_PREFERENCES,
  themeStore,
  type FontRole,
  type ThemePreference,
} from '../../state/preferences/theme';
import { CapabilityLists } from './CapabilityLists';
import { ChoiceCard } from './ChoiceCard';
import { FontSizeRow } from './FontSizeRow';
import { PacksList } from './PacksList';
import { ProviderSection } from './ProviderSection';
import { SectionShell } from './SectionShell';
import { CapabilityAdmin } from './CapabilityAdmin';
import { DoctorSection } from './DoctorSection';
import { IndexSection } from './IndexSection';
import '../../styles/panels/settings.css';
import { setLocale, useLocale, t as ui } from '../../i18n';


const THEME_WORDS: Record<ThemePreference, string> = {
  light: 'settings.theme.light',
  dark: 'settings.theme.dark',
  system: 'settings.theme.system',
};

const THEME_TEXT: Record<ThemePreference, string> = {
  light: 'settings.theme.light.hint',
  dark: 'settings.theme.dark.hint',
  system: 'settings.theme.system.hint',
};

const ROLE_WORDS: Record<FontRole, string> = {
  text: 'settings.font.text',
  code: 'settings.font.code',
  terminal: 'settings.font.terminal',
};

const ROLE_HINTS: Record<FontRole, string> = {
  text: 'settings.font.text.hint',
  code: 'settings.font.code.hint',
  terminal: 'settings.font.terminal.hint',
};

const ROLE_SAMPLE: Record<FontRole, string> = {
  text: 'settings.font.text.sample',
  code: 'settings.font.code.sample',
  terminal: 'settings.font.terminal.sample',
};

interface ProcessChoice {
  detail: 'brief' | 'standard' | 'verbose';
  title: string;
  body: string;
  testId: string;
}

// 每张卡说的是「屏幕上会多出或少掉什么」，不是档位名。读者要能不看效果就选对。
const PROCESS_CHOICES: readonly ProcessChoice[] = [
  {
    detail: 'brief',
    title: 'settings.process.brief.title',
    body: 'settings.process.brief.body',
    testId: 'process-brief',
  },
  {
    detail: 'standard',
    title: 'settings.process.standard.title',
    body: 'settings.process.standard.body',
    testId: 'process-standard',
  },
  {
    detail: 'verbose',
    title: 'settings.process.verbose.title',
    body: 'settings.process.verbose.body',
    testId: 'process-verbose',
  },
];

const SECTION_LINKS = [
  { id: 'appearance', label: 'settings.section.appearance', glyph: '◐' },
  { id: 'process', label: 'settings.section.process', glyph: '≡' },
  { id: 'provider', label: 'settings.section.provider', glyph: '◇' },
  { id: 'workbenches', label: 'settings.section.workbenches', glyph: '▦' },
  { id: 'capabilities', label: 'settings.section.capabilities', glyph: '✦' },
  { id: 'sandbox', label: 'settings.section.sandbox', glyph: '⚿' },
  { id: 'diagnostics', label: 'settings.section.diagnostics', glyph: '✚' },
  { id: 'index', label: 'settings.section.index', glyph: '⌕' },
  { id: 'about', label: 'settings.section.about', glyph: 'ⓘ' },
] as const;

type SectionId = (typeof SECTION_LINKS)[number]['id'];

export interface SettingsPageProps {
  /**
   * 工作台清单。传了就用传进来的；没传就从 GET /api/workspace/workbenches.ts 读一次，
   * 失败给消息和重试。两种来源都在页面上标明，读者分辨得出这是谁说的事实。
   */
  packs?: readonly WorkbenchInfo[];
  /**
   * 清单是从外面传进来的、而且读失败了时的原因。
   *
   * 与 packs 分开传，是因为「服务器没有包」和「包清单读不出来」必须是两句话：
   * 前者是服务器的事实，后者是网络的事实。只看 packs.length === 0 会把后者
   * 说成前者——一个把连接重置说成「这个服务器没有内置工作台」的页面，正是
   * workbenches store 的 loaded: false 存在的原因。
   */
  packsError?: string | null;
  /** 外面那份清单的重试入口；不传就画成一个没有按钮的错误。 */
  onRetryPacks?(): void;
  onBack?(): void;
}

interface CatalogState {
  packs: WorkbenchInfo[];
  loading: boolean;
  error: string | null;
}

interface ReportState {
  report: CapabilityReport | null;
  loading: boolean;
  error: string | null;
}

interface ProvidersState {
  report: ProviderReport | null;
  loading: boolean;
  error: string | null;
}

interface HealthState {
  health: Health | null;
  loading: boolean;
  error: string | null;
}

function messageOf(error: unknown, fallback: string): string {
  return error instanceof Error && error.message !== '' ? error.message : fallback;
}

/** 一个地址里的 ?token= 只读一次：与 App.tsx 结束时同样处理，读不到就是 ''。 */
function readToken(): string {
  try {
    return captureToken();
  } catch {
    return '';
  }
}

export function SettingsPage({ packs, packsError, onRetryPacks, onBack }: SettingsPageProps) {
  // 与 main.tsx 启动时用的是同一个 store：两个实例会在系统亮暗变化时互相覆盖。
  const theme = themeStore();
  const state = useSyncExternalStore(theme.subscribe, theme.get, theme.get);
  const locale = useLocale();

  const preferences = preferencesStore();
  const prefs = useSyncExternalStore(preferences.subscribe, preferences.getSnapshot, preferences.getSnapshot);

  // 没有传 packs 时自己去取的那一份。它只活在这个组件里：设置页关掉就没了，
  // 下一次打开重新读一遍——清单来自进程配置，不缓存反而最少说谎。
  const [catalog, setCatalog] = useState<CatalogState>(() => ({ packs: [], loading: false, error: null }));
  const [catalogSeq, setCatalogSeq] = useState(0);

  const [report, setReport] = useState<ReportState>({ report: null, loading: true, error: null });
  const [reportSeq, setReportSeq] = useState(0);
  const [providers, setProviders] = useState<ProvidersState>({ report: null, loading: true, error: null });
  const [providersSeq, setProvidersSeq] = useState(0);

  // 版本没有「重试」按钮：它只影响这一节的一行字，读不到就写「读不到」，
  // 所以这里没有序号——加一个永远不会被调的 setState 只是噪音。
  const [health, setHealth] = useState<HealthState>({ health: null, loading: true, error: null });

  // 一个客户端给两种读（工作台、能力）用，整个页面生命周期只建一次——token 来自地址栏，
  // 这个页面里它不会变，所以不需要「重建」。过期应答由各处的 live 标志与序号拦掉：
  // 连点两次「重试」时，先发后到的那一份不能盖掉后发的。
  const client = useRef<AgentEvolutionClient | null>(null);
  const clientFor = (): AgentEvolutionClient => {
    client.current ??= new AgentEvolutionClient({ token: readToken() });
    return client.current;
  };

  useEffect(() => {
    if (packs !== undefined) return;
    let live = true;
    setCatalog((current) => ({ ...current, loading: true, error: null }));
    clientFor()
      .workbenches()
      .then(
        (answer) => {
          if (!live) return;
          const list = Array.isArray(answer.workbenches) ? answer.workbenches : [];
          setCatalog({ packs: list, loading: false, error: null });
        },
        (error: unknown) => {
          if (!live) return;
          setCatalog({ packs: [], loading: false, error: messageOf(error, ui("dyn.901c899fb5")) });
        },
      );
    return () => {
      live = false;
    };
    // packs 只是「传没传」这一个开关，内容变了不需要重读。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [packs === undefined, catalogSeq]);

  useEffect(() => {
    let live = true;
    setReport((current) => ({ ...current, loading: true, error: null }));
    clientFor()
      .capabilities()
      .then(
        (value) => {
          if (!live) return;
          setReport({ report: value, loading: false, error: null });
        },
        (error: unknown) => {
          if (!live) return;
          // 失败时保留上一次的报告：报告不会中途变，丢掉它只会让读者看不见已经读到的东西。
          setReport((current) => ({ ...current, loading: false, error: messageOf(error, ui("dyn.21f7e17dc9")) }));
        },
      );
    return () => {
      live = false;
    };
  }, [reportSeq]);

  useEffect(() => {
    let live = true;
    setHealth((current) => ({ ...current, loading: true, error: null }));
    fetchHealth(clientFor().baseUrl).then(
      (health) => {
        if (!live) return;
        setHealth({ health, loading: false, error: null });
      },
      (error: unknown) => {
        if (!live) return;
        setHealth((current) => ({ ...current, loading: false, error: messageOf(error, ui("dyn.970f1be67f")) }));
      },
    );
    return () => {
      live = false;
    };
  }, []);

  const [activeSection, setActiveSection] = useState<SectionId>('appearance');
  const navRef = useRef<HTMLElement | null>(null);
  const dialogRef = useRef<HTMLElement | null>(null);
  const panelRef = useRef<HTMLDivElement | null>(null);

  const close = (): void => {
    onBack?.();
  };

  // 打开设置中心时焦点落在当前分类上，和 Morrow 的 SettingsModal 一样：
  // 键盘读者不会先穿过遮罩后的页面。只在挂载时做一次，切 tab 由点击/键盘自己管；
  // 卸载时把焦点还给打开它的那个按钮，否则关闭后焦点会落到 body。
  useEffect(() => {
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    navRef.current?.querySelector<HTMLButtonElement>('[role="tab"][aria-selected="true"]')?.focus();
    return () => {
      previous?.focus();
    };
  }, []);

  // 切分类回到顶部，避免从高的「外观」切到矮的「关于」时继承上一个滚动位置。
  useEffect(() => {
    if (panelRef.current !== null) panelRef.current.scrollTop = 0;
  }, [activeSection]);

  // 线路是进程级快照，但只在第一次打开这一节时读：默认页不必为一个没看的面板
  // 发请求。每次重新进入都重读，因为设置页关掉再打开可能已经重启过进程。
  useEffect(() => {
    if (activeSection !== 'provider') return;
    let live = true;
    setProviders((current) => ({ ...current, loading: true, error: null }));
    clientFor()
      .providers()
      .then(
        (value) => {
          if (!live) return;
          setProviders({ report: value, loading: false, error: null });
        },
        (error: unknown) => {
          if (!live) return;
          setProviders((current) => ({
            report: current.report,
            loading: false,
            error: messageOf(error, ui('settings.provider.error')),
          }));
        },
      );
    return () => {
      live = false;
    };
    // clientFor 是稳定引用；把它列进依赖只会让 lint 满意，不会让请求更正确。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeSection, providersSeq]);

  // Esc 关闭是 dialog 的基本约定；点击遮罩也关闭，两个入口都走同一个 onBack。
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent): void => {
      if (event.key !== 'Escape') return;
      event.preventDefault();
      event.stopPropagation();
      onBack?.();
    };
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [onBack]);

  // 把 Tab 圈在 dialog 内。未选中的 section 带 hidden，先被 closest('[hidden]') 排除；
  // 未选中的 tab 自己 tabIndex=-1，也不会混进列表。
  const onDialogKeyDown = (event: ReactKeyboardEvent<HTMLElement>): void => {
    if (event.key !== 'Tab') return;
    const dialog = dialogRef.current;
    if (dialog === null) return;
    const focusables = Array.from(
      dialog.querySelectorAll<HTMLElement>(
        'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
      ),
    ).filter((element) => element.tabIndex >= 0 && element.closest('[hidden]') === null);
    const first = focusables[0];
    const last = focusables[focusables.length - 1];
    if (first === undefined || last === undefined) return;
    if (event.shiftKey && document.activeElement === first) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && document.activeElement === last) {
      event.preventDefault();
      first.focus();
    }
  };

  const onNavKeyDown = (event: ReactKeyboardEvent<HTMLElement>): void => {
    const index = SECTION_LINKS.findIndex((link) => link.id === activeSection);
    let nextIndex: number | null = null;
    if (event.key === 'ArrowDown' || event.key === 'ArrowRight') {
      nextIndex = (index + 1) % SECTION_LINKS.length;
    } else if (event.key === 'ArrowUp' || event.key === 'ArrowLeft') {
      nextIndex = (index - 1 + SECTION_LINKS.length) % SECTION_LINKS.length;
    } else if (event.key === 'Home') {
      nextIndex = 0;
    } else if (event.key === 'End') {
      nextIndex = SECTION_LINKS.length - 1;
    }
    if (nextIndex === null) return;
    event.preventDefault();
    const next = SECTION_LINKS[nextIndex];
    if (next === undefined) return;
    setActiveSection(next.id);
    navRef.current?.querySelector<HTMLButtonElement>(`#settings-tab-${next.id}`)?.focus();
  };

  const shownPacks = packs ?? catalog.packs;

  return (
    <div
      className="settings-layer"
      data-testid="settings-page"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) close();
      }}
    >
      <section
        className="settings-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="settings-dialog-title"
        ref={dialogRef}
        tabIndex={-1}
        onKeyDown={onDialogKeyDown}
      >
        <header className="settings-dialog-head">
          <h1 id="settings-dialog-title">{ui('ui.7debf9cb03')}</h1>
          <button
            type="button"
            className="settings-dialog-close"
            aria-label={ui('close')}
            data-testid="settings-close"
            onClick={close}
          >
            <span aria-hidden="true">✕</span>
          </button>
        </header>

        <div className="settings-dialog-body">
          <nav
            className="settings-nav"
            aria-label={ui('ui.a8c7ae4f8e')}
            aria-orientation="vertical"
            data-testid="settings-nav"
            role="tablist"
            ref={navRef}
            onKeyDown={onNavKeyDown}
          >
            {SECTION_LINKS.map((link) => (
              <button
                key={link.id}
                id={`settings-tab-${link.id}`}
                type="button"
                role="tab"
                aria-selected={activeSection === link.id}
                aria-controls={`settings-${link.id}`}
                tabIndex={activeSection === link.id ? 0 : -1}
                className="settings-nav-link"
                data-testid={`settings-nav-${link.id}`}
                data-section={link.id}
                onClick={() => {
                  setActiveSection(link.id);
                }}
              >
                <span className="settings-nav-glyph" aria-hidden="true">{link.glyph}</span>
                {ui(link.label)}
              </button>
            ))}
          </nav>

          <div className="settings-panel" ref={panelRef}>
            <SectionShell
              id="appearance"
              title={ui('ui.09b58aa342')}
              lead={ui('ui.4f3251b097')}
              active={activeSection === 'appearance'}
            >
            <div className="settings-row">
              <span className="settings-label" id="settings-theme-label">{ui('ui.e848ddd482')}</span>
              <div className="settings-choices" role="radiogroup" aria-labelledby="settings-theme-label">
                {THEME_PREFERENCES.map((preference) => (
                  <button
                    key={preference}
                    type="button"
                    role="radio"
                    aria-checked={state.preference === preference}
                    className="button button-ghost settings-choice"
                    data-testid={`theme-${preference}`}
                    title={ui(THEME_TEXT[preference])}
                    onClick={() => {
                      theme.setPreference(preference);
                    }}
                  >
                    {ui(THEME_WORDS[preference])}
                  </button>
                ))}
              </div>
            </div>

            <div className="settings-row">
              <span className="settings-label" id="settings-language-label">
                {ui('settings.language')}
              </span>
              <div className="settings-choices" role="radiogroup" aria-labelledby="settings-language-label">
                <button
                  type="button"
                  role="radio"
                  aria-checked={locale === 'zh'}
                  className="button button-ghost settings-choice"
                  data-testid="locale-zh"
                  onClick={() => {
                    setLocale('zh');
                  }}
                >
                  {ui('settings.language.zh')}
                </button>
                <button
                  type="button"
                  role="radio"
                  aria-checked={locale === 'en'}
                  className="button button-ghost settings-choice"
                  data-testid="locale-en"
                  onClick={() => {
                    setLocale('en');
                  }}
                >
                  {ui('settings.language.en')}
                </button>
              </div>
            </div>

            <div data-testid="settings-font-sizes">
              {FONT_ROLES.map((role) => (
                <FontSizeRow
                  key={role}
                  role={role}
                  label={ui(ROLE_WORDS[role])}
                  hint={ui(ROLE_HINTS[role])}
                  sample={ui(ROLE_SAMPLE[role])}
                  value={state.fontSizes[role]}
                  defaultValue={DEFAULT_FONT_SIZES[role]}
                  onChange={(px) => {
                    theme.setFontSize(role, px);
                  }}
                  onReset={() => {
                    theme.setFontSize(role, DEFAULT_FONT_SIZES[role]);
                  }}
                />
              ))}
            </div>

            <p className="settings-note" role="note" data-testid="settings-font-coverage">{ui('ui.99b77f39be')}<code className="settings-pack-code">--agent-evolution-font-size-*</code>{ui('ui.5141ce6edb')}{' '}
              <code className="settings-pack-code">web/src/styles/base/typography.css</code>{ui('ui.15611b7e19')}</p>

            <div className="settings-row settings-row-actions">
              <button
                type="button"
                className="button"
                data-testid="settings-reset"
                onClick={() => {
                  theme.reset();
                }}
              >{ui('ui.65055bb8db')}</button>
              <span className="muted">{ui('ui.5b2bee2cb6')}</span>
            </div>
          </SectionShell>

          <SectionShell
            id="process"
            title={ui('ui.8bfc07941b')}
            lead={ui('ui.28509b90d0')}
            active={activeSection === 'process'}
          >
            <div className="settings-cards" role="radiogroup" aria-labelledby="settings-process-title">
              {PROCESS_CHOICES.map((choice) => (
                <ChoiceCard
                  key={choice.detail}
                  title={ui(choice.title)}
                  body={ui(choice.body)}
                  checked={prefs.process === choice.detail}
                  testId={choice.testId}
                  badge={
                    choice.detail === 'standard' ? <span className="settings-badge">{ui('ui.c8d09cf955')}</span> : undefined
                  }
                  onChoose={() => {
                    preferences.setProcess(choice.detail);
                  }}
                />
              ))}
            </div>
          </SectionShell>

          <SectionShell
            id="provider"
            title={ui('settings.section.provider')}
            lead={ui('settings.provider.lead')}
            active={activeSection === 'provider'}
          >
            <ProviderSection
              report={providers.report}
              loading={providers.loading}
              error={providers.error}
              writer={clientFor()}
              models={() => clientFor().providerModels()}
              onRetry={() => {
                setProvidersSeq((value) => value + 1);
              }}
            />
          </SectionShell>

          <SectionShell
            id="workbenches"
            title={ui('ui.8483cd2b08')}
            lead={ui('ui.28747b7434')}
            active={activeSection === 'workbenches'}
          >
            <p className="settings-callout" data-testid="settings-packs-not-a-switch">{ui('ui.25f5de6108')}</p>
            {packs !== undefined ? (
              // 外面传了清单：读的就是那一份，并明说是谁给的——读者要能分辨这是谁说的事实。
              // 空清单 + 有原因 = 读不出来，不是「一个都没有」；这两种必须分开画。
              packs.length === 0 && packsError ? (
                <div className="settings-readonly" role="alert" data-testid="settings-packs-error">
                  <p className="settings-note">{ui('ui.5710634c20')}{packsError}</p>
                  {onRetryPacks === undefined ? null : (
                    <div>
                      <button
                        type="button"
                        className="button"
                        data-testid="settings-packs-retry"
                        onClick={onRetryPacks}
                      >{ui('ui.e2d53a6d3a')}</button>
                    </div>
                  )}
                </div>
              ) : (
                <PacksList packs={packs} source={ui("dyn.90d98b6a10", { v1: String(packs.length) })} />
              )
            ) : catalog.loading && catalog.packs.length === 0 ? (
              <p className="settings-note" data-testid="settings-packs-loading">{ui('ui.f950213ab7')}</p>
            ) : catalog.error !== null ? (
              <div className="settings-readonly" role="alert" data-testid="settings-packs-error">
                <p className="settings-note">{ui('ui.5710634c20')}{catalog.error}</p>
                <div>
                  <button
                    type="button"
                    className="button"
                    data-testid="settings-packs-retry"
                    onClick={() => {
                      setCatalogSeq((n) => n + 1);
                    }}
                  >{ui('ui.e2d53a6d3a')}</button>
                </div>
              </div>
            ) : (
              <PacksList packs={shownPacks} source={ui('ui.67a3a784ab')} />
            )}
          </SectionShell>

          <SectionShell
            id="capabilities"
            title={ui('ui.eb9d53ce7f')}
            lead={ui('ui.a321c01c53')}
            active={activeSection === 'capabilities'}
          >
            <CapabilityLists
              report={report.report}
              loading={report.loading}
              error={report.error}
              onRetry={() => {
                setReportSeq((n) => n + 1);
              }}
            />
            <CapabilityAdmin client={clientFor()} />
          </SectionShell>

          <SectionShell
            id="sandbox"
            title={ui('ui.1088bdc334')}
            lead={ui('ui.46ba82963e')}
            active={activeSection === 'sandbox'}
          >
            <div className="settings-readonly settings-sandbox" data-testid="settings-sandbox-readonly">
              <p className="settings-callout" role="note">{ui('ui.6363b31351')}</p>
              <dl className="settings-kv">
                <dt>
                  <code className="settings-pack-code">--sandbox</code>
                </dt>
                <dd>{ui('ui.8f90f8cc95')}</dd>
                <dt>
                  <code className="settings-pack-code">--approve</code>
                </dt>
                <dd>{ui('ui.7984203bd3')}</dd>
              </dl>
              <div className="settings-why">
                <h3 className="settings-why-title">{ui('ui.7d026912ae')}</h3>
                <p className="settings-why-body">{ui('ui.2fcc6c941c')}</p>
              </div>
            </div>
          </SectionShell>

          <SectionShell
            id="diagnostics"
            title={ui('settings.section.diagnostics')}
            lead={ui('settings.doctor.lead')}
            active={activeSection === 'diagnostics'}
          >
            <DoctorSection client={clientFor()} />
          </SectionShell>

          <SectionShell
            id="index"
            title={ui('settings.section.index')}
            lead={ui('settings.index.lead')}
            active={activeSection === 'index'}
          >
            <IndexSection client={clientFor()} />
          </SectionShell>

          <SectionShell
            id="about"
            title={ui('ui.bed172efc9')}
            lead={ui('ui.cd45a3c06b')}
            active={activeSection === 'about'}
          >
            <dl className="settings-kv">
              <dt>{ui('ui.989d1affa0')}</dt>
              <dd>
                {health.loading ? (
                  <span data-testid="settings-version-loading">{ui('ui.f950213ab7')}</span>
                ) : health.health !== null && health.health.version !== '' ? (
                  <span data-testid="settings-version">{health.health.version}</span>
                ) : (
                  <span data-testid="settings-version">
                    —{' '}
                    <span className="muted" data-testid="settings-version-why">{ui('ui.c186ac8a42')}{health.error ?? ui("dyn.fdaf628848")}）
                    </span>
                  </span>
                )}
              </dd>
              <dt>{ui('ui.3c4065adbc')}</dt>
              <dd>{ui('ui.9b1e7e0c89')}</dd>
              <dt>{ui('ui.cf330d7daf')}</dt>
              <dd>{ui('ui.188d21fd15')}<code className="settings-pack-code">sessions/&lt;id&gt;.jsonl</code>{ui('ui.c4da9df3b4')}</dd>
            </dl>
            {health.error === null ? null : (
              <p className="settings-note">{ui('ui.854c95279d')}</p>
            )}
          </SectionShell>
          </div>
        </div>

        <footer className="settings-dialog-foot">
          <p className="settings-foot-note">{ui('settings.modal.note')}</p>
          <button
            type="button"
            className="button settings-done"
            data-testid="settings-done"
            onClick={close}
          >{ui('settings.modal.done')}</button>
        </footer>
      </section>
    </div>
  );
}