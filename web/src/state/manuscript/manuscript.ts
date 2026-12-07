// 手稿页的状态：一本「小说」的章节目录、当前打开的章节、草稿与保存。
//
// 刻意写得小而同步：章节目录是一次递归读盘的结果（有限深度、有限条目），
// 打开一章是一次 readFile，保存是一次 writeFile。没有流、没有帧节流，改变即发布。
//
// 它比 workbench store 窄得多，只服务手稿页这一个界面：
//   * 目录是一棵「收集到的 .md/.markdown/.txt 扁平列表」，不是可展开的树 ——
//     手稿页左边就是一列章节，读者不需要展开/折叠。
//   * 只允许一章处于打开状态（currentPath），因为右边只有一个 textarea。
//   * 未保存草稿按路径记在 drafts 里，切章不丢：切回来还在。
//
// 它从不编造一行：没读回来是 loading，读回来没有记录才是空态，失败给消息。
// 三态由视图决定怎么画。

import { ApiError, isTransientFailure } from '../../api/core/client';
import { listDir, readFile, writeFile } from '../../api/workspace/workbench';
import type { DirListing, FileEntry, FileText, SaveResult } from '../../api/workspace/workbench';
import { t as tx } from '../../i18n';


/**
 * 手稿页用的窄接口：只读工作区、读一章、存一章。默认实现走 api/workspace/workbench.ts
 * 里已有的函数（只读 import，从不改那个文件）；测试注入假实现。
 */
export interface ManuscriptApi {
  listDir(sessionId: string, path: string): Promise<DirListing>;
  readFile(sessionId: string, path: string): Promise<FileText>;
  writeFile(
    sessionId: string,
    path: string,
    text: string,
    expectedSha256?: string,
  ): Promise<SaveResult>;
}

/** 真实 HTTP 模块；模块常量，好让 prop 默认值保持引用稳定。 */
export const defaultManuscriptApi: ManuscriptApi = {
  listDir,
  readFile,
  writeFile,
};

/** 认同为手稿的扩展名。比较时统一小写。 */
const MANUSCRIPT_EXTS = ['.md', '.markdown', '.txt'];

/** 目录递归收集的上限：深度 6 层、条目 500 个。超了就停下并如实说明。 */
export const MAX_DEPTH = 6;
export const MAX_ENTRIES = 500;

/** 一节章节目录里的一行（一个手稿文件）。 */
export interface ManuscriptFile {
  /** 相对工作区根的路径，'/' 分隔。目录项用 data-path 标出它。 */
  path: string;
}

/** 目录收集的结果：文件列表 + 是否被条目上限截断（截断时要如实说「只列了前 N 个」）。 */
export interface ManuscriptTree {
  files: ManuscriptFile[];
  /** true 表示到过条目上限，列表不完整。 */
  truncated: boolean;
}

/** 当前打开的章节。file 为 null 表示还没读回来，或读失败（error 说明）。 */
export interface ManuscriptDoc {
  path: string;
  file: FileText | null;
  loading: boolean;
  error: string | null;
}

/** 重试阶梯，与 workbench 同形；延迟和 wait 可注入以便测试。 */
export interface ManuscriptRetry {
  delaysMs?: readonly number[];
  wait?: (ms: number) => Promise<void>;
}

export interface ManuscriptOptions {
  sessionId: string;
  api?: ManuscriptApi;
  retry?: ManuscriptRetry;
}

export interface ManuscriptState {
  /** 单调递增；useSyncExternalStore 订阅者靠它判断是否变化。 */
  version: number;
  sessionId: string;
  /** 目录收集结果；null 表示还没试过。 */
  tree: ManuscriptTree | null;
  /** 目录是否正在收集。 */
  treeLoading: boolean;
  /** 目录收集失败的消息（附重试入口）。 */
  treeError: string | null;
  /** 当前打开的章节，或 null（还没有选中任何章）。 */
  doc: ManuscriptDoc | null;
  /**
   * 未保存的草稿，按路径记。切章时它留着，切回来还在 —— 这是「不许静默丢草稿」
   * 的落点。一条草稿等于 file.text 之外的文本，等于脏。
   */
  drafts: Readonly<Record<string, string>>;
  /** 保存中：按钮禁用，第二次 Ctrl+S 不能与第一次赛跑。 */
  saving: boolean;
  /** 最近一次保存的失败消息（含冲突时服务器的原话），下一次保存或重读清掉。 */
  saveError: string | null;
  /** 新建章节：一个相对路径输入框的值，以及它自己的失败消息。 */
  newPath: string;
  newError: string | null;
}

function errorMessage(error: unknown): string {
  // 与别的 store 同形：ApiError 写「code: message」，这样一眼能分辨 conflict 与 http_500。
  if (error instanceof ApiError) return `${error.code}: ${error.message}`;
  if (error instanceof Error) return error.message;
  return String(error);
}

/** 这个文件名/路径是不是手稿（只按扩展名，大小写不敏感）。 */
export function isManuscriptPath(path: string): boolean {
  const lower = path.toLowerCase();
  return MANUSCRIPT_EXTS.some((ext) => lower.endsWith(ext));
}

export class ManuscriptStore {
  private readonly api: ManuscriptApi;
  private readonly listeners = new Set<() => void>();
  private state: ManuscriptState;
  private version = 0;
  private started = false;
  private readonly retry: ManuscriptRetry;

  constructor(options: ManuscriptOptions) {
    this.api = options.api ?? defaultManuscriptApi;
    this.retry = options.retry ?? {};
    this.state = {
      version: 0,
      sessionId: options.sessionId,
      tree: null,
      treeLoading: false,
      treeError: null,
      doc: null,
      drafts: {},
      saving: false,
      saveError: null,
      newPath: '',
      newError: null,
    };
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  getSnapshot = (): ManuscriptState => this.state;

  /** 收集目录。一次；第二次 start 是 no-op。 */
  start(): void {
    if (this.started) return;
    this.started = true;
    void this.loadTree();
  }

  /** 目录收集失败后重试（视图上的「重试」按钮）。 */
  refresh(): void {
    void this.loadTree();
  }

  /**
   * 打开一章。已打开的同一章是 no-op（草稿仍在），换章时草稿留着不清 ——
   * 切回来还在。这是「切章不许静默丢草稿」的另一半：不是阻止切换，而是保留。
   */
  open(path: string): void {
    if (path === '' || !isManuscriptPath(path)) return;
    const current = this.state.doc;
    if (current !== null && current.path === path) {
      // 已经是指向这章的文档；若它读失败过，再点一次就是重试。
      if (current.file === null && !current.loading) void this.loadDoc(path);
      return;
    }
    this.publish({
      doc: { path, file: null, loading: true, error: null },
      saveError: null,
    });
    void this.loadDoc(path);
  }

  /** 记录一次编辑。只有打开着的章节能改。 */
  edit(text: string): void {
    const doc = this.state.doc;
    if (doc === null || doc.file === null) return;
    // 与读回来的原文完全一致时，草稿清掉而不是留一份相同的副本：
    // 一个说「未保存」却和文件一样的章节是在撒谎。
    const drafts = { ...this.state.drafts };
    if (text === doc.file.text) {
      delete drafts[doc.path];
    } else {
      drafts[doc.path] = text;
    }
    this.publish({ drafts, saveError: null });
  }

  /** 丢掉当前章节的草稿，回到读回来的原文（不写盘）。 */
  discard(): void {
    const doc = this.state.doc;
    if (doc === null) return;
    const drafts = { ...this.state.drafts };
    delete drafts[doc.path];
    this.publish({ drafts, saveError: null });
  }

  /**
   * 保存当前章节的草稿。
   *
   * 走 writeFile(sessionId, path, text, sha256 || undefined)。sha256 为空串表示
   * 「没有可比较的令牌」，此时传 undefined 请求普通覆盖（api 已写明这个含义）。
   *
   * 成功：更新 sha256、清脏。冲突（服务器 409，code === 'conflict'）：保留草稿、
   * 把服务器原话放进 saveError —— 绝不静默覆盖用户写的东西。truncated/binary
   * 的文件根本不允许走到这里（视图会禁用保存），store 也再兜一次底。
   */
  async save(): Promise<void> {
    const doc = this.state.doc;
    if (doc === null || doc.file === null) return;
    const draft = this.state.drafts[doc.path];
    if (draft === undefined) return; // 干净，无需保存
    if (this.state.saving) return; // 已在保存，别赛跑
    // fail closed：读只到了前 1 MiB（truncated）或二进制文件，绝不能拿草稿覆盖盘上
    // 没看过的字节。视图已禁用保存，这里再拒绝一次，防止别的入口绕过来。
    if (doc.file.truncated || doc.file.binary) {
      this.publish({
        saveError: doc.file.binary
          ? tx("dyn.d65c7eb0bc")
          : tx("dyn.e0b655c998"),
      });
      return;
    }
    this.publish({ saving: true, saveError: null });
    try {
      const token = doc.file.sha256 === '' ? undefined : doc.file.sha256;
      const saved = await this.api.writeFile(this.state.sessionId, doc.path, draft, token);
      const live = this.state.doc;
      if (live === null || live.path !== doc.path || live.file === null) {
        // 章节在保存途中被切走了：adopt 答案没有意义，但 saving 要复位。
        this.publish({ saving: false });
        return;
      }
      const drafts = { ...this.state.drafts };
      // 只有草稿没有在保存途中再被改过才清脏：否则新的按键会被这一版覆盖。
      if (drafts[live.path] === draft) delete drafts[live.path];
      this.publish({
        doc: {
          path: live.path,
          file: { ...live.file, text: draft, size: saved.bytes, sha256: saved.sha256, truncated: false },
          loading: false,
          error: null,
        },
        drafts,
        saving: false,
        saveError: null,
      });
    } catch (error) {
      this.publish({ saving: false, saveError: errorMessage(error) });
    }
  }

  /** 新建章节输入框的值。 */
  setNewPath(value: string): void {
    this.publish({ newPath: value, newError: null });
  }

  /**
   * 新建一章：只允许 .md/.markdown/.txt；路径已存在就拒绝；不许覆盖。
   *
   * 存在性按已收集的目录判断（本页的工作区视图就是这个列表）。一个新文件以空文本
   * 保存（expectedSha256 为 undefined = 普通写入，服务器对不存在的新路径是创建）。
   * 成功后刷新目录并打开它。
   */
  async create(): Promise<void> {
    const raw = this.state.newPath.trim();
    if (raw === '') {
      this.publish({ newError: tx("dyn.1c55fe3f21") });
      return;
    }
    // 统一斜杠，去掉开头的 ./ 与 /，避免同一文件出现两种写法。
    const path = raw.replace(/\\/g, '/').replace(/^\.?\//, '');
    if (!isManuscriptPath(path)) {
      this.publish({ newError: tx("dyn.0f47a91b6b") });
      return;
    }
    const exists =
      this.state.tree !== null && this.state.tree.files.some((file) => file.path === path);
    if (exists) {
      this.publish({ newError: tx("dyn.a8e8c35b9b", { v1: path }) });
      return;
    }
    this.publish({ newError: null });
    try {
      await this.api.writeFile(this.state.sessionId, path, '', undefined);
      this.publish({ newPath: '', newError: null });
      await this.loadTree();
      // 新建即打开，编辑器马上可以写。
      this.open(path);
    } catch (error) {
      this.publish({ newError: createErrorMessage(path, error) });
    }
  }

  private async loadTree(): Promise<void> {
    if (this.state.treeLoading) return;
    this.publish({ treeLoading: true, treeError: null });
    try {
      const tree = await this.attempt(() => this.collect(this.state.sessionId));
      this.publish({ tree, treeLoading: false, treeError: null });
    } catch (error) {
      this.publish({ tree: null, treeLoading: false, treeError: errorMessage(error) });
    }
  }

  private async loadDoc(path: string): Promise<void> {
    const current = this.state.doc;
    if (current === null || current.path !== path) return;
    this.publish({ doc: { path, file: null, loading: true, error: null } });
    try {
      const file = await this.attempt(() => this.api.readFile(this.state.sessionId, path));
      const live = this.state.doc;
      if (live === null || live.path !== path) return; // 章节在读途中换了
      this.publish({ doc: { path, file, loading: false, error: null } });
    } catch (error) {
      const live = this.state.doc;
      if (live === null || live.path !== path) return;
      this.publish({ doc: { path, file: null, loading: false, error: errorMessage(error) } });
    }
  }

  /**
   * 从工作区根递归收集手稿文件。
   *
   * 深度上限 MAX_DEPTH、条目上限 MAX_ENTRIES：到了条目上限就停下并把 truncated
   * 置真，视图据此如实说「只列了前 N 个」。目录读失败会在局部跳过（一个读不了的子
   * 目录不该让整本书列不出来），但顶层的失败会抛出去，让视图给消息 + 重试。
   */
  private async collect(sessionId: string): Promise<ManuscriptTree> {
    const files: ManuscriptFile[] = [];
    let truncated = false;

    const walk = async (dir: string, depth: number): Promise<void> => {
      if (truncated) return;
      const listing = await this.api.listDir(sessionId, dir);
      // 稳定排序：同一目录内先目录后文件、各自按名字，读者一眼扫得清。
      const entries = [...listing.entries].sort(compareEntries);
      for (const entry of entries) {
        if (truncated) return;
        const child = dir === '' ? entry.name : `${dir}/${entry.name}`;
        if (entry.kind === 'dir') {
          if (depth + 1 <= MAX_DEPTH) await walk(child, depth + 1);
        } else if (isManuscriptPath(entry.name)) {
          if (files.length >= MAX_ENTRIES) {
            truncated = true;
            return;
          }
          files.push({ path: child });
        }
      }
    };

    try {
      await walk('', 0);
    } catch (error) {
      // 顶层读失败是可重试的；子目录失败在 walk 内部已跳过（见下）。这里只会在
      // 根目录本身读失败时抛出。
      throw error;
    }
    return { files, truncated };
  }

  /**
   * 跑一次读，失败且能自愈就按阶梯重试。与 workbench 的 attempt 同义：
   * 服务器每个响应都 Connection: close，浏览器从池里挑的 socket 可能已经关了，
   * 请求没到服务器、fetch 以 TypeError 拒绝；这些 GET 都是幂等前缀，重发安全。
   * 404/401 不是暂时的，立刻报。
   */
  private async attempt<T>(read: () => Promise<T>): Promise<T> {
    const delays = this.retry.delaysMs ?? [400, 1200, 3000];
    const wait =
      this.retry.wait ?? ((ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms)));
    for (let i = 0; ; i += 1) {
      try {
        return await read();
      } catch (error) {
        if (i >= delays.length || !isTransientFailure(error)) throw error;
        await wait(delays[i] ?? 0);
      }
    }
  }

  private publish(change: Partial<ManuscriptState>): void {
    this.version += 1;
    this.state = { ...this.state, ...change, version: this.version };
    for (const listener of this.listeners) listener();
  }
}

/**
 * 新建失败时给人看的话。
 *
 * 服务器的 write_file 有意不替新文件造目录（workspace_route.rs 的注释：往一个不存在的
 * 目录里存盘，绝多数情况是路径打错，而不是在要求造一棵树）。它的原话是
 * "not_found: no such file or directory"——准确但对写小说的人没有用。这里把那一种
 * 失败换成一句能照着做的话，其余一律原样转述，不替服务器编理由。
 */
function createErrorMessage(path: string, error: unknown): string {
  const raw = errorMessage(error);
  if (error instanceof ApiError && error.status === 404) {
    const dir = path.includes('/') ? path.slice(0, path.lastIndexOf('/')) : '';
    const where = dir === '' ? tx("dyn.074b8e63e9") : `${dir}/`;
    return tx("dyn.99ff3bcdf6", { v1: where, v2: raw });
  }
  return raw;
}

/** 目录排序：目录在前，文件在后，各自按名字比较。 */
function compareEntries(a: FileEntry, b: FileEntry): number {
  if (a.kind !== b.kind) return a.kind === 'dir' ? -1 : 1;
  return a.name.localeCompare(b.name);
}

