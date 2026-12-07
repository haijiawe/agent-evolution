// 手稿页：左边章节目录，右边正文，底部字数/行数，保存与冲突处理。
//
// 这是给写小说用的界面，不是代码编辑器 —— 所以右边是没有行号的 textarea，
// line-height 1.8，正文列约 72ch 居中。所有读写都走 state/manuscript/manuscript.ts；
// 这个组件只负责画和把用户动作转成 store 调用。
//
// 契约：export interface ManuscriptPageProps { sessionId: string; api?: ManuscriptApi }
// api 缺省时用 state/manuscript/manuscript.ts 的 defaultManuscriptApi（它转发到 api/workspace/workbench.ts
// 里已有的函数），测试注入假实现。
import { useCallback, useEffect, useRef, useSyncExternalStore } from 'react';
import type { KeyboardEvent, ReactElement } from 'react';
import {
  ManuscriptStore,
  type ManuscriptApi,
} from '../../state/manuscript/manuscript';
import '../../styles/panels/manuscript.css';
import { t as ui } from '../../i18n';


/** 手稿页的 props：sessionId 必填，api 可注入（缺省走真实 HTTP 实现）。 */
export interface ManuscriptPageProps {
  sessionId: string;
  api?: ManuscriptApi;
}

/** 按字符数算字数：Array.from 让代理对（emoji、生僻字）算一个字，与 [...text] 同义。 */
export function countCharacters(text: string): number {
  return Array.from(text).length;
}

/** 行数：空文本 0 行，否则按 \n 数（末尾换行不额外算一行空行）。 */
export function countLines(text: string): number {
  if (text === '') return 0;
  const lines = text.split('\n');
  // 末尾恰好一个换行时，split 会多出一个空串；那是「最后一行结束了」，不是新的一行。
  if (lines.length > 1 && lines[lines.length - 1] === '') return lines.length - 1;
  return lines.length;
}

export function ManuscriptPage({ sessionId, api }: ManuscriptPageProps): ReactElement {
  // store 属于这一次挂载：sessionId 或 api 变了就重建。用 useRef 保住在整个
  // 生命周期里稳定，避免每次渲染都 new 一个 store 丢失状态。
  const storeRef = useRef<ManuscriptStore | null>(null);
  if (storeRef.current === null) {
    storeRef.current = new ManuscriptStore({ sessionId, api });
  }
  const store = storeRef.current;

  const state = useSyncExternalStore(store.subscribe, store.getSnapshot);
  const newInputRef = useRef<HTMLInputElement | null>(null);

  // 挂载时收集一次目录。start 内部幂等。
  useEffect(() => {
    store.start();
  }, [store]);

  const onKeyDown = useCallback(
    (event: KeyboardEvent<HTMLTextAreaElement>) => {
      // Ctrl+S / Cmd+S 保存，并拦下浏览器默认的「另存网页」。
      if ((event.ctrlKey || event.metaKey) && (event.key === 's' || event.key === 'S')) {
        event.preventDefault();
        void store.save();
      }
    },
    [store],
  );

  const doc = state.doc;
  const draft = doc !== null ? state.drafts[doc.path] : undefined;
  // 当前正文以草稿优先；没有草稿就是读回来的原文；都还没有就是空串。
  const text = draft ?? doc?.file?.text ?? '';
  const dirty = draft !== undefined;
  const chars = countCharacters(text);
  const lines = countLines(text);
  const binary = doc?.file?.binary === true;
  const truncated = doc?.file?.truncated === true;

  // 保存按钮的禁用理由，按优先级：没可保存的内容 / 保存中 / truncated / binary。
  const saveDisabledReason: string | null =
    doc === null || doc.file === null
      ? ui("dyn.b78370d645")
      : binary
        ? ui("dyn.1376c32e08")
        : truncated
          ? ui("dyn.a8d346fc1a")
          : state.saving
            ? ui("dyn.9ca32f988d")
            : !dirty
              ? ui("dyn.cdb90fc678")
              : null;
  const canSave = saveDisabledReason === null;

  // 未保存章节的路径集合，供目录项标「未保存」。
  const unsavedPaths = state.drafts;

  return (
    <div className="manuscript" data-testid="manuscript-page">
      {/* ---- 左：章节目录 ---- */}
      <aside className="manuscript-sidebar">
        <div className="manuscript-sidebar-head">
          <span className="manuscript-sidebar-title">{ui('ui.e54d3bce2a')}</span>
          <button
            type="button"
            className="manuscript-refresh"
            data-testid="manuscript-refresh"
            onClick={() => store.refresh()}
            title={ui('ui.a73643f77b')}
          >{ui('ui.38108eaa1d')}</button>
        </div>

        <div className="manuscript-list" data-testid="manuscript-list">
          {state.treeLoading && state.tree === null ? (
            <p className="manuscript-note muted">{ui('ui.f950213ab7')}</p>
          ) : state.treeError !== null ? (
            <div className="manuscript-error" data-testid="manuscript-error" role="alert">
              <p>{state.treeError}</p>
              <button
                type="button"
                className="manuscript-retry"
                onClick={() => store.refresh()}
              >{ui('ui.e2d53a6d3a')}</button>
            </div>
          ) : state.tree !== null && state.tree.files.length === 0 ? (
            <div className="manuscript-empty">
              <p className="manuscript-note">{ui('ui.e21107ac0b')}</p>
              <p className="manuscript-note muted">{ui('ui.e792646291')}</p>
            </div>
          ) : (
            <ul className="manuscript-files">
              {(state.tree?.files ?? []).map((file) => {
                const active = state.doc?.path === file.path;
                const unsaved = unsavedPaths[file.path] !== undefined;
                return (
                  <li key={file.path}>
                    <button
                      type="button"
                      className={
                        'manuscript-file' + (active ? ' manuscript-file-active' : '')
                      }
                      data-path={file.path}
                      aria-current={active ? 'true' : undefined}
                      onClick={() => store.open(file.path)}
                      title={file.path}
                    >
                      <span className="manuscript-file-name">{file.path}</span>
                      {unsaved ? (
                        <span className="manuscript-file-dirty" title={ui('ui.14a5d1900c')}>{ui('ui.4123f1faaa')}</span>
                      ) : null}
                    </button>
                  </li>
                );
              })}
            </ul>
          )}
          {state.tree !== null && state.tree.truncated ? (
            <p className="manuscript-note muted">{ui('ui.1fb2b1660e')}{state.tree.files.length}{ui('ui.0580822589')}</p>
          ) : null}
        </div>

        {/* ---- 新建章节 ---- */}
        <div className="manuscript-new" data-testid="manuscript-new">
          <input
            ref={newInputRef}
            className="manuscript-new-input"
            type="text"
            value={state.newPath}
            placeholder={ui('ui.426e11ddad')}
            aria-label={ui('ui.a369bf24df')}
            onChange={(event) => store.setNewPath(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === 'Enter') {
                event.preventDefault();
                void store.create();
              }
            }}
          />
          <button type="button" className="manuscript-new-btn" onClick={() => void store.create()}>{ui('ui.0cda8d1c71')}</button>
          {state.newError !== null ? (
            <p className="manuscript-new-error" role="alert">
              {state.newError}
            </p>
          ) : null}
        </div>
      </aside>

      {/* ---- 右：正文 ---- */}
      <section className="manuscript-main">
        {doc === null ? (
          <div className="manuscript-placeholder muted">{ui('ui.edf40f32b3')}</div>
        ) : doc.loading ? (
          <div className="manuscript-placeholder muted">{ui('ui.f950213ab7')}</div>
        ) : doc.error !== null ? (
          <div className="manuscript-error" data-testid="manuscript-error" role="alert">
            <p>{doc.error}</p>
            <button type="button" className="manuscript-retry" onClick={() => store.open(doc.path)}>{ui('ui.e2d53a6d3a')}</button>
          </div>
        ) : binary ? (
          <div className="manuscript-placeholder" data-testid="manuscript-error" role="alert">{ui('ui.fa623435e9')}</div>
        ) : (
          <>
            <div className="manuscript-header">
              <span className="manuscript-path mono" title={doc.path}>
                {doc.path}
              </span>
            </div>
            {truncated ? (
              <p className="manuscript-warning" data-testid="manuscript-error" role="alert">{ui('ui.ec47ef6e84')}</p>
            ) : null}
            {state.saveError !== null ? (
              <p className="manuscript-save-error" data-testid="manuscript-error" role="alert">
                {state.saveError}
              </p>
            ) : null}
            <div className="manuscript-editor-wrap">
              <textarea
                className="manuscript-editor"
                data-testid="manuscript-editor"
                value={text}
                readOnly={truncated || binary}
                spellCheck={false}
                onChange={(event) => store.edit(event.target.value)}
                onKeyDown={onKeyDown}
              />
            </div>
            <div className="manuscript-footer">
              <span className="manuscript-count" data-testid="manuscript-count">
                {chars}{ui('ui.1fae00f520')}{lines}{ui('ui.2a2b777ae4')}</span>
              {dirty ? <span className="manuscript-dirty-mark">{ui('ui.4123f1faaa')}</span> : null}
              <button
                type="button"
                className="manuscript-save"
                data-testid="manuscript-save"
                disabled={!canSave}
                title={saveDisabledReason ?? ui("dyn.34e9a1a30f")}
                onClick={() => void store.save()}
              >
                {state.saving ? ui("dyn.6644f06197") : ui("dyn.fadf24dbc5")}
              </button>
            </div>
          </>
        )}
      </section>
    </div>
  );
}
