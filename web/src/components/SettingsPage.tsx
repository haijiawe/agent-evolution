// 设置页：外观、过程可见性、工作台、能力、沙箱与审批、关于。
//
// 形状是 DSH 的设置外壳：左侧节约 180px 的节导航，右侧一节一块。节导航只是
// 锚点，不是路由——设置页还没有深链需求，为它加一套 hash 规则会和 App.tsx 的
// 路由抢所有权（那是 lead 的文件）。
//
// 三条设计约束，写在源代码里因为它们会被读者质疑：
//
//   1. 字号现在真的改像素：改一个角色就调 themeStore().setFontSize，store 落盘并
//      把 --hearth-font-size-* 写到 <html>；web/src/styles/typography.css 里有选择器
//      读这些变量。typography.css 的覆盖范围由它自己的文件头列清单——它没有覆盖的
//      表面（大多数 11px 的次要标签）仍然写死像素，这一点在那一节里也说了出来。
//   2. 沙箱与审批这一节一个可写的控件都没有，理由画在屏幕上：一个能在界面上放宽
//      沙箱的开关绕开了启动参数与审批，那不是设置，是后门。SettingsPage.test.tsx
//      有一条测试钉住「这一节里没有任何 input/select/textarea/contenteditable」。
//   3. 读不回来的东西写「读取中…」「读不到」，不画成空态。版本来自 GET /healthz，
//      它在 404 或断网时就是「—」，绝不按协议版本号编一个。
import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { HearthClient, captureToken } from '../api/client';
import { HeaderVersion } from '../api/protocol';
import type { Health, WorkbenchInfo } from '../api/types';
import type { CapabilityReport } from '../api/capabilities';
import { preferencesStore } from '../state/preferences';
import {
  DEFAULT_FONT_SIZES,
  FONT_ROLES,
  THEME_PREFERENCES,
  themeStore,
  type FontRole,
  type ThemePreference,
} from '../state/theme';
import { CapabilityLists } from './settings/CapabilityLists';
import { ChoiceCard } from './settings/ChoiceCard';
import { FontSizeRow } from './settings/FontSizeRow';
import { PacksList } from './settings/PacksList';
import { SectionShell } from './settings/SectionShell';
import '../styles/settings.css';

const THEME_WORDS: Record<ThemePreference, string> = {
  light: '浅色',
  dark: '深色',
  system: '跟随系统',
};

const THEME_TEXT: Record<ThemePreference, string> = {
  light: '亮色底、深色字。在强光下读得清。',
  dark: '深色底、浅色字。夜里不刺眼。',
  system: '跟着操作系统的深色模式走；系统变了它跟着变。',
};

const ROLE_WORDS: Record<FontRole, string> = {
  text: '正文',
  code: '代码',
  terminal: '终端',
};

const ROLE_HINTS: Record<FontRole, string> = {
  text: '对话正文、你的输入框、工具卡里的正文',
  code: '代码块与行内代码、工作台的代码视图',
  terminal: '终端日志与终端的输入行',
};

const ROLE_SAMPLE: Record<FontRole, string> = {
  text: 'Ag 正文与输入框',
  code: 'const n = 42;',
  terminal: '$ npx vitest run',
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
    title: '精简',
    body: '只留对话正文，以及需要你动手的卡片（审批、要你回答的问题）。工具调用、过程行、轮结束页脚都收起来。',
    testId: 'process-brief',
  },
  {
    detail: 'standard',
    title: '标准',
    body: '对话正文 + 工具卡 + 轮结束页脚；推理与过程行收成一行。默认档。',
    testId: 'process-standard',
  },
  {
    detail: 'verbose',
    title: '详细',
    body: '全部摊开：推理、每一次工具调用与输出、过程行、轮结束页脚都在。排查用。',
    testId: 'process-verbose',
  },
];

const SECTION_LINKS: readonly { id: string; label: string }[] = [
  { id: 'appearance', label: '外观' },
  { id: 'process', label: '过程可见性' },
  { id: 'workbenches', label: '工作台' },
  { id: 'capabilities', label: '能力' },
  { id: 'sandbox', label: '沙箱与审批' },
  { id: 'about', label: '关于' },
];

export interface SettingsPageProps {
  /**
   * 工作台清单。传了就用传进来的；没传就从 GET /api/workbenches 读一次，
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

interface HealthState {
  health: Health | null;
  loading: boolean;
  error: string | null;
}

function messageOf(error: unknown, fallback: string): string {
  return error instanceof Error && error.message !== '' ? error.message : fallback;
}

/**
 * 把 /healthz 的应答收窄成 Health；版本不是非空字符串时返回 null。
 *
 * 为什么收窄而不是直接断言：这一节的全部价值是「不编」。应答是别人写的 JSON，
 * 一个缺 version 的 healthz 只能变成屏幕上的「—」，不能变成一个空格或者 0。
 * /healthz 是不鉴权的，所以这里按 HeaderVersion 发协议头没有必要——但带上它代价
 * 为零，而且让这条请求和其余请求走同一个版本口径。
 */
function readHealth(body: unknown): Health | null {
  if (typeof body !== 'object' || body === null) return null;
  const record = body as Record<string, unknown>;
  const version = record['version'];
  if (typeof version !== 'string' || version.trim() === '') return null;
  return {
    status: typeof record['status'] === 'string' ? record['status'] : '',
    protocol: typeof record['protocol'] === 'number' ? record['protocol'] : 0,
    version,
    uptimeMs: typeof record['uptimeMs'] === 'number' ? record['uptimeMs'] : 0,
  };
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

  const preferences = preferencesStore();
  const prefs = useSyncExternalStore(preferences.subscribe, preferences.getSnapshot, preferences.getSnapshot);

  // 没有传 packs 时自己去取的那一份。它只活在这个组件里：设置页关掉就没了，
  // 下一次打开重新读一遍——清单来自进程配置，不缓存反而最少说谎。
  const [catalog, setCatalog] = useState<CatalogState>(() => ({ packs: [], loading: false, error: null }));
  const [catalogSeq, setCatalogSeq] = useState(0);

  const [report, setReport] = useState<ReportState>({ report: null, loading: true, error: null });
  const [reportSeq, setReportSeq] = useState(0);

  // 版本没有「重试」按钮：它只影响这一节的一行字，读不到就写「读不到」，
  // 所以这里没有序号——加一个永远不会被调的 setState 只是噪音。
  const [health, setHealth] = useState<HealthState>({ health: null, loading: true, error: null });

  // 一个客户端给两种读（工作台、能力）用，整个页面生命周期只建一次——token 来自地址栏，
  // 这个页面里它不会变，所以不需要「重建」。过期应答由各处的 live 标志与序号拦掉：
  // 连点两次「重试」时，先发后到的那一份不能盖掉后发的。
  const client = useRef<HearthClient | null>(null);
  const clientFor = (): HearthClient => {
    client.current ??= new HearthClient({ token: readToken() });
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
          setCatalog({ packs: [], loading: false, error: messageOf(error, '工作台清单读不出来') });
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
          setReport((current) => ({ ...current, loading: false, error: messageOf(error, '能力信息不可用') }));
        },
      );
    return () => {
      live = false;
    };
  }, [reportSeq]);

  useEffect(() => {
    let live = true;
    setHealth((current) => ({ ...current, loading: true, error: null }));
    const fetchImpl: typeof fetch =
      typeof fetch === 'function' ? fetch : () => Promise.reject(new Error('这个环境没有 fetch'));
    fetchImpl('/healthz', { headers: { Accept: 'application/json', [HeaderVersion]: '1' } })
      .then((response) => {
        if (!response.ok) throw new Error(`/healthz 回了 ${String(response.status)}`);
        return response.json() as Promise<unknown>;
      })
      .then(
        (body) => {
          if (!live) return;
          const health = readHealth(body);
          setHealth({
            health,
            loading: false,
            error: health === null ? '/healthz 的应答里没有版本字段' : null,
          });
        },
        (error: unknown) => {
          if (!live) return;
          setHealth((current) => ({ ...current, loading: false, error: messageOf(error, '/healthz 读不到') }));
        },
      );
    return () => {
      live = false;
    };
  }, []);

  const scrollTo = useCallback((id: string) => {
    const target = document.getElementById(`settings-${id}`);
    target?.scrollIntoView?.({ block: 'start' });
  }, []);

  const shownPacks = packs ?? catalog.packs;

  return (
    <main className="screen settings" data-testid="settings-page">
      <header className="settings-head">
        <button
          type="button"
          className="button button-ghost"
          data-testid="settings-back"
          onClick={() => {
            onBack?.();
          }}
        >
          ← 返回
        </button>
        <h1>设置</h1>
      </header>

      <div className="settings-body">
        <nav className="settings-nav" aria-label="设置导航" data-testid="settings-nav">
          {SECTION_LINKS.map((link, index) => (
            <button
              key={link.id}
              type="button"
              className="settings-nav-link"
              data-testid={`settings-nav-${link.id}`}
              data-fallback={index === 0 ? 'true' : undefined}
              aria-current={index === 0 ? 'location' : undefined}
              onClick={() => {
                scrollTo(link.id);
              }}
            >
              {link.label}
            </button>
          ))}
        </nav>

        <div className="settings-content">
          <SectionShell
            id="appearance"
            title="外观"
            lead="主题与字号存在这台机器的浏览器里（localStorage），不改服务器上的任何东西。"
          >
            <div className="settings-row">
              <span className="settings-label" id="settings-theme-label">
                主题
              </span>
              <div className="settings-choices" role="radiogroup" aria-labelledby="settings-theme-label">
                {THEME_PREFERENCES.map((preference) => (
                  <button
                    key={preference}
                    type="button"
                    role="radio"
                    aria-checked={state.preference === preference}
                    className="button button-ghost settings-choice"
                    data-testid={`theme-${preference}`}
                    title={THEME_TEXT[preference]}
                    onClick={() => {
                      theme.setPreference(preference);
                    }}
                  >
                    {THEME_WORDS[preference]}
                  </button>
                ))}
              </div>
            </div>

            <div data-testid="settings-font-sizes">
              {FONT_ROLES.map((role) => (
                <FontSizeRow
                  key={role}
                  role={role}
                  label={ROLE_WORDS[role]}
                  hint={ROLE_HINTS[role]}
                  sample={ROLE_SAMPLE[role]}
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

            <p className="settings-note" role="note" data-testid="settings-font-coverage">
              改动立刻生效，并写进 <code className="settings-pack-code">--hearth-font-size-*</code>。
              覆盖的是正文、代码与终端这几块主要表面；侧栏、状态栏、时间戳这类 10–11px 的
              次要文字仍然写死像素，不跟着变。逐条清单写在{' '}
              <code className="settings-pack-code">web/src/styles/typography.css</code> 的文件头。
            </p>

            <div className="settings-row">
              <button
                type="button"
                className="button"
                data-testid="settings-reset"
                onClick={() => {
                  theme.reset();
                }}
              >
                恢复默认（主题与字号）
              </button>
              <span className="muted">主题回到跟随系统，三个字号回到各自默认值。</span>
            </div>
          </SectionShell>

          <SectionShell
            id="process"
            title="过程可见性"
            lead="决定转录里画多少行。只影响你看得见什么，不影响代理做什么，也不改变模型收到的内容。"
          >
            <div className="settings-cards" role="radiogroup" aria-labelledby="settings-process-title">
              {PROCESS_CHOICES.map((choice) => (
                <ChoiceCard
                  key={choice.detail}
                  title={choice.title}
                  body={choice.body}
                  checked={prefs.process === choice.detail}
                  testId={choice.testId}
                  badge={
                    choice.detail === 'standard' ? <span className="settings-badge">默认</span> : undefined
                  }
                  onChoose={() => {
                    preferences.setProcess(choice.detail);
                  }}
                />
              ))}
            </div>
          </SectionShell>

          <SectionShell
            id="workbenches"
            title="工作台"
            lead="工作台决定一个会话能用哪些工具、开哪个坞、带哪些标签。"
          >
            <p className="settings-callout" data-testid="settings-packs-not-a-switch">
              提示词正文不在这里发布：浏览器只拿到名称、坞、标签与工具范围，拿不到模型会读到的指令。
              切换工作台在会话头部做——这里是清单，不是开关。
            </p>
            {packs !== undefined ? (
              // 外面传了清单：读的就是那一份，并明说是谁给的——读者要能分辨这是谁说的事实。
              // 空清单 + 有原因 = 读不出来，不是「一个都没有」；这两种必须分开画。
              packs.length === 0 && packsError ? (
                <div className="settings-readonly" role="alert" data-testid="settings-packs-error">
                  <p className="settings-note">读不到工作台清单：{packsError}</p>
                  {onRetryPacks === undefined ? null : (
                    <div>
                      <button
                        type="button"
                        className="button"
                        data-testid="settings-packs-retry"
                        onClick={onRetryPacks}
                      >
                        重试
                      </button>
                    </div>
                  )}
                </div>
              ) : (
                <PacksList packs={packs} source={`外面传进来的（当前 ${String(packs.length)} 个）`} />
              )
            ) : catalog.loading && catalog.packs.length === 0 ? (
              <p className="settings-note" data-testid="settings-packs-loading">
                读取中…
              </p>
            ) : catalog.error !== null ? (
              <div className="settings-readonly" role="alert" data-testid="settings-packs-error">
                <p className="settings-note">读不到工作台清单：{catalog.error}</p>
                <div>
                  <button
                    type="button"
                    className="button"
                    data-testid="settings-packs-retry"
                    onClick={() => {
                      setCatalogSeq((n) => n + 1);
                    }}
                  >
                    重试
                  </button>
                </div>
              </div>
            ) : (
              <PacksList packs={shownPacks} source="从 GET /api/workbenches 读到的" />
            )}
          </SectionShell>

          <SectionShell
            id="capabilities"
            title="能力"
            lead="这个进程配置了哪些技能、专家与团队。只读：这些来自启动时的配置与工作区里的文件，改它们要去改那些文件。"
          >
            <CapabilityLists
              report={report.report}
              loading={report.loading}
              error={report.error}
              onRetry={() => {
                setReportSeq((n) => n + 1);
              }}
            />
          </SectionShell>

          <SectionShell
            id="sandbox"
            title="沙箱与审批"
            lead="这一节只读。上面没有、也不会有任何能改策略的控件。"
          >
            <div className="settings-readonly" data-testid="settings-sandbox-readonly">
              <p className="settings-callout" role="note">
                一个能在界面上放宽沙箱（或关掉审批）的开关就是后门：绕开启动参数与审批链，
                让一次被点错的按钮变成一次没有约束的写入。所以沙箱与审批只由启动这个进程的
                命令行参数决定，界面只负责把当前是什么讲清楚。
              </p>
              <dl className="settings-kv">
                <dt>
                  <code className="settings-pack-code">--sandbox</code>
                </dt>
                <dd>
                  决定文件与进程操作有没有边界：受约束时越界会被拒绝，而不是默默放行；约束不起来时进程拒绝启动，
                  而不是安静地不受约束地跑。
                </dd>
                <dt>
                  <code className="settings-pack-code">--approve</code>
                </dt>
                <dd>决定哪些工具调用要先停下来等人点同意；它不改变沙箱，沙箱也不改变它。</dd>
                <dt>为什么不在界面上给</dt>
                <dd>
                  网页能改的策略等于任何人都能改：一个被诱导的链接、一次复制粘贴就能把沙箱放宽，
                  而那正是沙箱要防的东西。要换策略，就带着参数重启进程——那件事每次都要被看见。
                </dd>
              </dl>
            </div>
          </SectionShell>

          <SectionShell
            id="about"
            title="关于"
            lead="hearth 是一个本地优先的编码代理：事件日志是唯一真相，界面只是它的一面镜子。"
          >
            <dl className="settings-kv">
              <dt>版本</dt>
              <dd>
                {health.loading ? (
                  <span data-testid="settings-version-loading">读取中…</span>
                ) : health.health !== null && health.health.version !== '' ? (
                  <span data-testid="settings-version">{health.health.version}</span>
                ) : (
                  <span data-testid="settings-version">
                    —{' '}
                    <span className="muted" data-testid="settings-version-why">
                      （没读到：{health.error ?? '应答里没有版本字段'}）
                    </span>
                  </span>
                )}
              </dd>
              <dt>界面</dt>
              <dd>React 19 + TypeScript，由 hearth 服务器在同一端口发布（无框架、无运行时依赖）。</dd>
              <dt>这个项目做什么</dt>
              <dd>
                把一次会话的每一步写进 <code className="settings-pack-code">sessions/&lt;id&gt;.jsonl</code>，
                永不重写；重启不丢东西，日志本身就能被人读懂。
              </dd>
            </dl>
            {health.error === null ? null : (
              <p className="settings-note">版本读不到时这里只写「—」，不按协议版本号编一个。</p>
            )}
          </SectionShell>
        </div>
      </div>
    </main>
  );
}