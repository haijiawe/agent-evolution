// DSH util-values 子集：原件只用到穷尽检查。
export function assertNever(value: never): never {
  throw new Error('unreachable: ' + String(value));
}
