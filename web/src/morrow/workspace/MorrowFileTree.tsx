// 文件树。「文件」那一节原来是根目录的一层清单（最多 40 项），参考实现
// （Morrow files.tsx 的 FileTree）给的是一棵可展开的树：目录点开才读那一层，
// 收起时保留已读到的内容，缩进表达层级。
//
// 三条规矩，都来自「画了就必须是真的」：
//   1. **只读。** 预览壳没有文件读取能力，所以这里不画「点击打开文件」——点了没反应
//      的行比没有这一行更糟。文件名 + 相对路径就够。
//   2. **按需加载。** 只加载用户点开的那一层，绝不预取整棵树：工作区里可能有一个
//      node_modules，预取就是一次 DoS。
//   3. **错误留在它的节点上。** 某个子目录读失败时只标红那一行；清空整棵树等于说
//      「这个工作区没了」，而事实只是「这一个目录没读到」。
//
// 深度上限同理：树本身是无限的，而面板只有 360/420px 两档宽度，超过四层之后
// 缩进已经把名字挤没了；到顶时说一句人话，不再发请求。
//
// 行的类名沿用面板里已有的 `mo-proj-file` / `mo-proj-file-name` / `mo-proj-file-size`：
// 名字与大小的排版在 morrow-projects.css 里已经写好一份，这里只补树自己的东西
// （三角、缩进、节点注解），两份样式各管一段，免得同一行被画两遍。
import { useCallback, useEffect, useRef, useState } from 'react';
import type { CSSProperties, JSX } from 'react';
import { Fragment } from 'react';
import type { DirListing, FileEntry } from '../../api/workspace/workbench';
import { t as ui } from '../../i18n';
import './morrow-filetree.css';

/** 最多展开到第几层。根目录是第 0 层，所以这个数字就是「能看见的最大缩进」。 */
export const MAX_DEPTH = 4;

export interface MorrowFileTreeProps {
  /** 用哪条会话的工作区（文件属于会话，不属于项目）。 */
  sessionId: string;
  /** 列一层目录。生产走 api/workspace/workbench.ts 的 listDir；测试注入假的，用来数请求次数。 */
  listFiles: (sessionId: string, path: string) => Promise<DirListing>;
}

/** 树里的一行。path 是工作区相对路径，同时也是这一行的 React key。 */
interface Node {
  name: string;
  kind: FileEntry['kind'];
  /** 只有文件有；目录没有大小，不编一个 0 出来。 */
  size?: number;
  path: string;
  depth: number;
}

/** 挂在一个节点下面的说明（空目录、读失败、正在读）。 */
interface Note {
  text: string;
  error: boolean;
}

function toNodes(entries: readonly FileEntry[], parent: string, depth: number): Node[] {
  return entries.map((entry) => {
    const node: Node = {
      name: entry.name,
      kind: entry.kind,
      path: parent === '' ? entry.name : parent + '/' + entry.name,
      depth,
    };
    // 目录的 size 是「不知道」，不是 0：把两件事写成同一个数字就是撒谎。
    if (typeof entry.size === 'number') node.size = entry.size;
    return node;
  });
}

function without(set: Set<string>, key: string): Set<string> {
  if (!set.has(key)) return set;
  const next = new Set(set);
  next.delete(key);
  return next;
}

/**
 * 缩进层级交给 CSS 变量，而不是在 JS 里算像素。
 *
 * 这样 jsdom 也能读到「这一行在第几层」（测试要证明缩进确实变深），而真正的
 * 间距仍然只有 morrow-filetree.css 一处知道。自定义属性不在 CSSProperties 的
 * 类型里，所以这里做一次收窄断言。
 */
function indent(depth: number): CSSProperties {
  return { '--mft-depth': depth } as CSSProperties;
}

function errText(failure: unknown, fallback: string): string {
  if (failure instanceof Error && failure.message.trim() !== '') return failure.message;
  return fallback;
}

export function MorrowFileTree({ sessionId, listFiles }: MorrowFileTreeProps): JSX.Element {
  // 内容和展开状态是两回事：收起一个目录不丢掉已经读到的内容，再展开就不用
  // 再请求一次。键是工作区相对路径，根目录是空串。
  const [levels, setLevels] = useState<Map<string, Node[]>>(() => new Map());
  const [open, setOpen] = useState<Set<string>>(() => new Set());
  const [busy, setBusy] = useState<Set<string>>(() => new Set());
  const [notes, setNotes] = useState<Map<string, Note>>(() => new Map());
  const [rootError, setRootError] = useState<string | null>(null);
  const [rootLoading, setRootLoading] = useState(true);

  // 换项目（换会话）之后，上一个工作区迟到的响应不许画到这棵树上。每装载一次
  // 就换一个代次，晚到的回调对着代次一比就知道自己过期了。
  const generation = useRef(0);

  useEffect(() => {
    generation.current += 1;
    const mine = generation.current;
    setLevels(new Map());
    setOpen(new Set());
    setBusy(new Set());
    setNotes(new Map());
    setRootError(null);
    setRootLoading(true);
    listFiles(sessionId, '').then(
      (listing) => {
        if (generation.current !== mine) return;
        setLevels(new Map([['', toNodes(listing.entries, '', 0)]]));
        setRootLoading(false);
      },
      (failure: unknown) => {
        if (generation.current !== mine) return;
        // 根目录读不到时说一句话，绝不画一棵假树（这条规矩沿用自 MorrowProjects）。
        setRootError(errText(failure, ui('morrow.filetree.listFailed')));
        setRootLoading(false);
      },
    );
  }, [sessionId, listFiles]);

  /** 读一层子目录。失败只写在这一个节点上，兄弟目录和已经展开的内容保持原样。 */
  const load = useCallback(
    (path: string, depth: number): void => {
      const mine = generation.current;
      setBusy((previous) => new Set(previous).add(path));
      setNotes((previous) => {
        const next = new Map(previous);
        next.delete(path);
        return next;
      });
      listFiles(sessionId, path).then(
        (listing) => {
          if (generation.current !== mine) return;
          setLevels((previous) => new Map(previous).set(path, toNodes(listing.entries, path, depth)));
          setBusy((previous) => without(previous, path));
        },
        (failure: unknown) => {
          if (generation.current !== mine) return;
          setNotes((previous) =>
            new Map(previous).set(path, {
              text: ui('morrow.filetree.dirFailed', {
                v1: errText(failure, ui('morrow.filetree.reasonMissing')),
              }),
              error: true,
            }),
          );
          setBusy((previous) => without(previous, path));
        },
      );
    },
    [listFiles, sessionId],
  );

  const toggle = (node: Node): void => {
    const path = node.path;
    if (open.has(path)) {
      setOpen((previous) => without(previous, path));
      return;
    }
    setOpen((previous) => new Set(previous).add(path));
    // 到顶了只展开一个空节点并说明原因：请求一个可能是 node_modules 的目录，
    // 等于把一个点击变成一次 DoS。
    if (node.depth >= MAX_DEPTH) return;
    // 已经读过、或者正在读：不重复发请求。
    if (levels.has(path) || busy.has(path)) return;
    load(path, node.depth + 1);
  };

  /** 一个节点下面的说明。缩进对齐到它的子级，读起来才是「这一层的注解」。 */
  const renderNote = (path: string, depth: number): JSX.Element | null => {
    if (busy.has(path)) {
      return (
        <p key={path + '/busy'} className="mft-note" style={indent(depth)}>
          {ui('morrow.filetree.reading')}
        </p>
      );
    }
    const note = notes.get(path);
    if (note === undefined) return null;
    return (
      <p key={path + '/note'} className={'mft-note' + (note.error ? ' is-error' : '')} style={indent(depth)}>
        {note.text}
      </p>
    );
  };

  /** 画某一层的子项。只画已经读到的层，没读到的目录下面什么都没有。 */
  const renderLevel = (parent: string, depth: number): JSX.Element[] => {
    const children = levels.get(parent) ?? [];
    if (children.length === 0) {
      return [
        <p key={parent + '/empty'} className="mft-note" style={indent(depth)}>
          {ui('morrow.filetree.emptyDir')}
        </p>,
      ];
    }
    return children.map((node) =>
      node.kind === 'dir' ? (
        <Fragment key={node.path}>
          <button
            type="button"
            className={
              'mft-row mo-proj-file is-dir' +
              (open.has(node.path) ? ' is-open' : '') +
              (notes.get(node.path)?.error === true ? ' is-failed' : '')
            }
            style={indent(node.depth)}
            aria-expanded={open.has(node.path)}
            data-path={node.path}
            title={node.path}
            onClick={() => toggle(node)}
          >
            <span className="mft-caret" aria-hidden>
              ▸
            </span>
            {/* 目录名带一个斜杠：这是面板里一直以来的写法，也让人一眼看出它不是文件 */}
            <span className="mo-proj-file-name mo-truncate">{node.name}/</span>
            <span className="mo-proj-file-size mo-mono">
              {levels.has(node.path)
                ? ui('morrow.filetree.itemCount', {
                    v1: levels.get(node.path)?.length ?? 0,
                  })
                : ui('morrow.filetree.directory')}
            </span>
          </button>
          {open.has(node.path) ? (
            <>
              {node.depth >= MAX_DEPTH ? (
                <p className="mft-note" style={indent(node.depth + 1)}>
                  {ui('morrow.filetree.maxDepth')}
                </p>
              ) : null}
              {renderNote(node.path, node.depth + 1)}
              {levels.has(node.path) ? renderLevel(node.path, node.depth + 1) : null}
            </>
          ) : null}
        </Fragment>
      ) : (
        <div
          key={node.path}
          className="mft-row mo-proj-file is-file"
          style={indent(node.depth)}
          data-path={node.path}
          title={node.path}
        >
          <span className="mft-caret" aria-hidden>
            ▸
          </span>
          <span className="mo-proj-file-name mo-truncate">{node.name}</span>
          <span className="mo-proj-file-size mo-mono">
            {typeof node.size === 'number' ? node.size + ' B' : '—'}
          </span>
        </div>
      ),
    );
  };

  return (
    <div className="mft-tree" aria-label={ui('morrow.filetree.aria')}>
      {rootError !== null ? (
        <p className="mft-root-note" role="status">
          {ui('morrow.filetree.rootFailed', { v1: rootError })}
        </p>
      ) : rootLoading ? (
        <p className="mft-root-note">{ui('morrow.filetree.rootLoading')}</p>
      ) : (
        renderLevel('', 0)
      )}
    </div>
  );
}
