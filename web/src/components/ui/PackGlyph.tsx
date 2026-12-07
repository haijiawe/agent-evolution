// 工作台字形：给已知的内置包一枚线条符号，未知/自定义包保留它自己的 emoji。
//
// 为什么不用 emoji：双区工坊的整套界面是纸、墨、细线；彩色 emoji 在深林绿选中卡
// 或纸白底上都会变成另一个图库的碎片。字形是文案的标点，不是插画。
// 只映射内置的三个 slug；自定义包没有依据，就照它自己写的 emoji 显示。

import type { WorkbenchInfo } from '../../api/core/protocol';

const KNOWN_GLYPHS: Readonly<Record<string, string>> = Object.freeze({
  general: '◇',
  coding: '⌘',
  writing: '✎',
});

/** 一个工作台在导航、选择器与卡片上显示的字形。 */
export function packGlyph(pack: WorkbenchInfo): string {
  const known = KNOWN_GLYPHS[pack.slug];
  if (known !== undefined) return known;
  return pack.emoji.trim() === '' ? '▧' : pack.emoji;
}
