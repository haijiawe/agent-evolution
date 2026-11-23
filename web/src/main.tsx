import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { App } from './App';
import { themeStore } from './state/theme';
import './styles/tokens.css';
import './styles.css';
// 字号接线：放在 styles.css 之后，用 --hearth-font-size-* 覆盖主要文字表面。
// 覆盖了哪些、没覆盖哪些写在文件头（settings 那一轮实测的清单）。
import './styles/typography.css';
// composer/状态栏/工具面板的版式修复：必须排在 styles.css 之后才能覆盖它。
// 放在组件里 import 会排在 styles.css 之前（main.tsx 第 3 行先求值 App），覆盖会静默失效。
import './styles/composer.css';
// 中列阅读列：748px 居中、去行分隔线、分级行距、调试标记只在详细档。
// 同样必须排在 styles.css 之后。
import './styles/chat.css';
// DSH 切片令牌桥：必须在 tokens.css 之后、且晚于 chat.css，覆盖才生效。
import './styles/chat-bridge.css';
// 方案 C「双区工坊」：最后加载，统一纸面、窄对话列、右栏画布与新会话/设置页。
// 只覆盖视觉与版式，不改事件协议、停靠语义与审批逻辑。
import './styles/studio.css';

// 首帧之前把亮/暗与字号落到 <html>，避免先闪一帧错误的主题。
themeStore();

const root = document.getElementById('root');
if (root === null) throw new Error('#root is missing from index.html');

createRoot(root).render(
  <StrictMode>
    <App />
  </StrictMode>,
);