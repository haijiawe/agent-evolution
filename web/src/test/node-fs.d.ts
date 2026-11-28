// The web dependency budget deliberately excludes `@types/node`. One test
// reads a CSS source file to guard a breakpoint rule that jsdom cannot
// evaluate, so only that one Node builtin is declared here.
declare module 'node:fs' {
  export function readFileSync(path: string, encoding: 'utf8'): string;
}
