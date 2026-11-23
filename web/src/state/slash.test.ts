import { describe, expect, it } from 'vitest';
import { runSlash, slashHelp } from './slash';

describe('runSlash', () => {
  it('leaves an ordinary message alone', () => {
    expect(runSlash('请看一下 src/main.ts', false)).toEqual({ handled: false });
  });

  it('toggles plan mode and does not send anything', () => {
    const on = runSlash('/plan', false);
    expect(on.handled).toBe(true);
    expect(on.command).toBe('plan');
    expect(on.plan).toBe(true);
    expect(on.message).toContain('计划模式：开');
    const off = runSlash('/plan', true);
    expect(off.plan).toBe(false);
    expect(off.message).toContain('计划模式：关');
  });

  it('is case-insensitive and tolerates surrounding spaces on the command word', () => {
    expect(runSlash('/PLAN', false).plan).toBe(true);
    expect(runSlash('/help ', false).message).toBe(slashHelp());
  });

  it('lists the commands for /help', () => {
    const help = runSlash('/help', false);
    expect(help.handled).toBe(true);
    expect(help.plan).toBeUndefined();
    expect(help.message).toContain('/plan');
  });

  it('refuses an unknown slash word instead of sending it, and says how to send one literally', () => {
    const bad = runSlash('/nope', false);
    expect(bad.handled).toBe(true);
    expect(bad.plan).toBeUndefined();
    expect(bad.message).toContain('没有这个命令');
    expect(bad.message).toContain('前面加一个空格');
  });

  it('treats a leading space as an escape, so a message may begin with a slash', () => {
    expect(runSlash(' /etc/hosts 是哪个进程写的？', false)).toEqual({ handled: false });
  });
});
