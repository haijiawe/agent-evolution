// 工作台切换器：会话头里的一个 button + listbox。
//
// 版式与交互参考 DSH 0.2.2-rc.5（MIT）：@deepseek-ai/dsh-client-ui-conversation 的
// .titleRow 与 @deepseek-ai/dsh-client-ui-sidebar-right 的角落按钮座位；没有搬
// 任何品牌资产（字体、图、名称、徽标）。
//
// 三个决定，都是为了不骗人：
//
//   * value 为 null 或空串时显示「未记录」，绝不猜成 general。这个字段是后加的，
//     旧日志里根本不存在它；替读者补一个默认值，等于把「日志没写」说成
//     「日志写了 general」。
//   * 服务端拒绝一次切换时理由原样显示（409 是有一轮还在跑，400 会带 known
//     列表），不改写、不截断成一句话。
//   * disabled 时点不开：切换正在飞的时候让人再点一次，只会得到第二个 409。
//
// 焦点模型是最小的 roving focus：打开后焦点落进 listbox，方向键在选项之间移动，
// Enter 选，Escape 关并把焦点还给按钮。不用 combobox/aria-activedescendant，
// 因为读屏软件对「按钮 + listbox」这个组合的支持比 combobox 老实。
import { useEffect, useId, useRef, useState } from 'react';
import type { KeyboardEvent } from 'react';
import type { WorkbenchInfo } from '../../api/core/protocol';
import { packGlyph } from '../ui/PackGlyph';
import '../../styles/shell/header.css';
import { t as ui, workbenchDescription, workbenchName } from '../../i18n';


export interface WorkbenchPickerProps {
  /** 日志里记录的包 slug；null 表示这份日志没写过这个字段。 */
  value: string | null;
  /** GET /api/workbenches 的清单，顺序即展示顺序。 */
  packs: WorkbenchInfo[];
  /** 一次切换还在飞：按钮禁用，也不打开列表。 */
  disabled: boolean;
  /**
   * 会话详情还没读回来。此时不许显示「未记录」——那是一句关于日志的断言，
   * 而这一刻我们还没读它。真机上量过：创建后 294ms 详情才落地，这中间
   * 写「未记录」就是在猜。
   */
  loading?: boolean;
  /** 服务端拒绝的理由，原样显示在按钮下方。 */
  error: string | null;
  /** 读者选中某个包。参数是 slug，不是名字。 */
  onPick(slug: string): void;
}

/** 未记录的标签。抽出来是为了让「不猜」这件事在代码里只有一处。 */
const UNRECORDED = 'dyn.f1b46a8c5d';

export function WorkbenchPicker({ value, packs, disabled, loading = false, error, onPick }: WorkbenchPickerProps) {
  const [open, setOpen] = useState(false);
  const [activeIndex, setActiveIndex] = useState(0);
  const rootRef = useRef<HTMLDivElement>(null);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const listRef = useRef<HTMLUListElement>(null);
  const listId = useId();

  // 当前项按 slug 找；找不到（日志指向一个已被删掉的包）就原样显示 slug，
  // 因为那是日志里真实写过的东西，比空白可信。
  const current = packs.find((pack) => pack.slug === value) ?? null;
  const recorded = value !== null && value !== '';
  // 只有「还在读、而且手上确实没有值」时才说读取中：切换的 201 已经给了事实，
  // 那就照实显示，不许用一句读取中把已知的事实盖回去。
  const pending = loading && !recorded;
  const currentLabel = current === null
    ? (value === null ? '' : workbenchName(value, value))
    : current.builtin
      ? workbenchName(current.slug, current.name)
      : current.name;
  const label = pending ? ui("ui.f950213ab7") : recorded ? currentLabel : ui(UNRECORDED);
  const inert = disabled || pending;

  // 一次切换失败后禁用会解除，但列表不该自己弹回来。
  useEffect(() => {
    if (inert) setOpen(false);
  }, [inert]);

  // 打开后把焦点送进列表：方向键才有地方落。activeIndex 变化时跟着走，
  // 这就是 roving focus。
  useEffect(() => {
    if (!open) return;
    const options = listRef.current?.querySelectorAll<HTMLElement>('[role="option"]') ?? null;
    if (options === null || options.length === 0) return;
    const target = options[Math.min(activeIndex, options.length - 1)] ?? null;
    target?.focus();
  }, [open, activeIndex]);

  // 点外面关闭。用 mousedown 而不是 click：click 要等 mouseup，读者按下就
  // 走开时那次点击永远不会到，列表会留在屏幕上。
  useEffect(() => {
    if (!open) return;
    const onDocumentDown = (event: MouseEvent): void => {
      const root = rootRef.current;
      if (root === null) return;
      if (event.target instanceof Node && root.contains(event.target)) return;
      setOpen(false);
    };
    document.addEventListener('mousedown', onDocumentDown);
    return () => {
      document.removeEventListener('mousedown', onDocumentDown);
    };
  }, [open]);

  function openList(): void {
    const index = packs.findIndex((pack) => pack.slug === value);
    setActiveIndex(index >= 0 ? index : 0);
    setOpen(true);
  }

  function closeList(): void {
    setOpen(false);
    buttonRef.current?.focus();
  }

  function choose(slug: string): void {
    closeList();
    onPick(slug);
  }

  function toggle(): void {
    if (inert) return;
    if (open) {
      closeList();
      return;
    }
    openList();
  }

  function onButtonKeyDown(event: KeyboardEvent<HTMLButtonElement>): void {
    if (inert) return;
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      if (!open) openList();
      return;
    }
    if (event.key === 'Escape' && open) {
      event.preventDefault();
      closeList();
    }
  }

  function onListKeyDown(event: KeyboardEvent<HTMLUListElement>): void {
    if (event.key === 'Escape') {
      event.preventDefault();
      closeList();
      return;
    }
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      const count = packs.length;
      if (count === 0) return;
      const step = event.key === 'ArrowDown' ? 1 : -1;
      setActiveIndex((index) => (index + step + count) % count);
      return;
    }
    if (event.key === 'Home' || event.key === 'End') {
      event.preventDefault();
      if (packs.length === 0) return;
      setActiveIndex(event.key === 'Home' ? 0 : packs.length - 1);
      return;
    }
    if (event.key === 'Enter' || event.key === ' ') {
      event.preventDefault();
      const pack = packs[activeIndex];
      if (pack === undefined) return;
      choose(pack.slug);
    }
  }

  const showPanel = open || error !== null;

  return (
    <div className="hs-picker" ref={rootRef} data-testid="workbench-picker">
      <button
        type="button"
        ref={buttonRef}
        className="hs-picker-button"
        data-testid="workbench-picker-button"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? listId : undefined}
        aria-label={ui("dyn.0b0a3804a9", { v1: label })}
        title={pending ? ui("dyn.91791b2e24") : recorded ? ui("dyn.0b0a3804a9", { v1: label }) : ui("dyn.c68eba8f36")}
        disabled={inert}
        onClick={toggle}
        onKeyDown={onButtonKeyDown}
      >
        <span className="hs-picker-emoji" aria-hidden="true">
          {current === null ? '▧' : packGlyph(current)}
        </span>
        <span className="hs-picker-name">{label}</span>
        <span className="hs-picker-caret" aria-hidden="true">
          ▾
        </span>
      </button>

      {showPanel && (
        <div className="hs-picker-panel">
          {error !== null && (
            <p className="hs-picker-error" role="alert" data-testid="workbench-picker-error">
              {error}
            </p>
          )}
          {open && (
            <ul
              id={listId}
              ref={listRef}
              className="hs-picker-list"
              role="listbox"
              aria-label={ui('ui.8483cd2b08')}
              data-testid="workbench-picker-list"
              onKeyDown={onListKeyDown}
            >
              {packs.map((pack) => {
                const selected = pack.slug === value;
                return (
                  <li
                    key={pack.slug}
                    role="option"
                    aria-selected={selected}
                    tabIndex={-1}
                    className="hs-pick"
                    data-testid={`workbench-option-${pack.slug}`}
                    onClick={() => {
                      choose(pack.slug);
                    }}
                  >
                    {/* 勾是给「当前是哪一个」的第二重证据：颜色不算证据。 */}
                    <span className="hs-pick-check" aria-hidden="true">
                      {selected ? '✓' : ''}
                    </span>
                    <span className="hs-pick-emoji" aria-hidden="true">
                      {packGlyph(pack)}
                    </span>
                    <span className="hs-pick-body">
                      <span className="hs-pick-name">
                        {pack.builtin ? workbenchName(pack.slug, pack.name) : pack.name}
                      </span>
                      <span className="hs-pick-desc">
                        {pack.builtin ? workbenchDescription(pack.slug, pack.description) : pack.description}
                      </span>
                    </span>
                  </li>
                );
              })}
              {packs.length === 0 && <li className="hs-pick-empty">{ui('ui.2a9204087e')}</li>}
            </ul>
          )}
        </div>
      )}
    </div>
  );
}
