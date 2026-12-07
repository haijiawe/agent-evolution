// Monaco ships `edcore.main.js` without a declaration file. It is the editor
// core plus every editor contribution, and re-exports `editor.api` exactly; the
// declaration mirrors that re-export so the app keeps the public API types.
declare module 'monaco-editor/esm/vs/editor/edcore.main' {
  export * from 'monaco-editor/esm/vs/editor/editor.api';
}
