import { describe, expect, it } from 'vitest';
import type { PendingApproval } from '../../../api/core/protocol';
import { approvalRiskOf, riskActionText, riskLevelText, riskScopeText } from './approvalRisk';

function pending(tool: string, args?: unknown): PendingApproval {
  return { approvalId: 'a1', callId: 'c1', tool, ...(args === undefined ? {} : { args }), requestedAt: 0 };
}

describe('approvalRiskOf', () => {
  it('a plain shell command is a shell action and asks for a human look', () => {
    const risk = approvalRiskOf(pending('shell', { command: 'cargo test' }));
    expect(risk.action).toBe('shell');
    expect(risk.target).toBe('cargo test');
    expect(risk.level).toBe('medium');
    expect(risk.destructive).toBe(false);
    expect(risk.reasons.join('')).toContain('命令内容需要人来判断');
    expect(riskActionText(risk, 'shell')).toContain('cargo test');
  });

  it('a destructive pattern raises the level but never claims it ran', () => {
    const risk = approvalRiskOf(pending('shell', { command: 'rm -rf /' }));
    expect(risk.action).toBe('delete');
    expect(risk.destructive).toBe(true);
    expect(risk.level).toBe('high');
    expect(risk.reasons.join('')).toContain('不代表它一定会执行');
  });

  it('escalate is the server boundary and lifts a destructive call to critical', () => {
    const risk = approvalRiskOf(pending('shell', { command: 'rm -rf /tmp/x', escalate: true }));
    expect(risk.outsideWorkspace).toBe(true);
    expect(risk.level).toBe('critical');
    expect(risk.reasons.join('')).toContain('越过沙箱边界');
  });

  it('a delete tool is high even when its arguments are unreadable', () => {
    const risk = approvalRiskOf(pending('delete_file', null));
    expect(risk.action).toBe('delete');
    expect(risk.level).toBe('high');
    expect(risk.target).toBeNull();
    expect(risk.reasons.join('')).toContain('这个工具会删除数据');
  });

  it('write and read tools name their path and their own limits', () => {
    const write = approvalRiskOf(pending('fs_write', { path: 'src/main.rs' }));
    expect(write.action).toBe('write');
    expect(write.target).toBe('src/main.rs');
    expect(write.level).toBe('medium');

    const read = approvalRiskOf(pending('fs_read', { path: 'C:\\outside\\secret.txt' }));
    expect(read.action).toBe('read');
    expect(read.level).toBe('low');
    expect(read.reasons.join('')).toContain('只读');
  });

  it('a network tool is medium and keeps the URL', () => {
    const risk = approvalRiskOf(pending('web_fetch', { url: 'https://example.test/a' }));
    expect(risk.action).toBe('network');
    expect(risk.networked).toBe(true);
    expect(risk.target).toBe('https://example.test/a');
    expect(risk.level).toBe('medium');
  });

  it('ask_user is not a tool execution and says so', () => {
    const risk = approvalRiskOf(pending('ask_user', { question: 'which branch?' }));
    expect(risk.action).toBe('ask');
    expect(risk.reasons.join('')).toContain('不是工具执行');
  });

  it('an unknown tool keeps the raw shape and does not invent safety', () => {
    const risk = approvalRiskOf(pending('mystery_tool', { target: 'x' }));
    expect(risk.action).toBe('tool');
    expect(risk.target).toBe('x');
    expect(risk.level).toBe('medium');
    expect(risk.reasons.join('')).toContain('工具形状未识别');
  });

  it('the level names are person words, not internal enum values', () => {
    expect(riskLevelText('critical')).toBe('极高');
    expect(riskLevelText('high')).toBe('高');
    expect(riskLevelText('medium')).toBe('中');
    expect(riskLevelText('low')).toBe('低');
  });

  it('a shell scope says only that no crossing was requested, never "inside the workspace"', () => {
    const risk = approvalRiskOf(pending('shell', { command: 'cargo test' }));
    const scope = riskScopeText(risk, 'shell');
    expect(scope).toContain('未申请越界');
    expect(scope).not.toContain('工作区内');
  });

  it('scope names the boundary only where the server proved it', () => {
    const outside = approvalRiskOf(pending('shell', { command: 'cat /etc/hosts', escalate: true }));
    expect(riskScopeText(outside, 'shell')).toContain('工作区外');

    const network = approvalRiskOf(pending('web_fetch', { url: 'https://example.test' }));
    expect(riskScopeText(network, 'web_fetch')).toContain('网络');

    const write = approvalRiskOf(pending('fs_write', { path: 'src/main.rs' }));
    expect(riskScopeText(write, 'fs_write')).toContain('工作区内');
  });

  it('scope is absent for a question and for an unknown tool', () => {
    const ask = approvalRiskOf(pending('ask_user', { question: 'which branch?' }));
    expect(riskScopeText(ask, 'ask_user')).toBeNull();

    const unknown = approvalRiskOf(pending('mystery_tool', { target: 'x' }));
    expect(riskScopeText(unknown, 'mystery_tool')).toBeNull();
  });
});
