// TranscriptRow 的调试标记门控（任务书 fix-chatcol）。
//
// 序号 / 调用 id / 块 id 这类调试地址只在「详细」档画；精简/标准留事实本身。
// detail 可选、默认 verbose：rows.test.tsx 直接渲染单行不传档位，仍要看到全部
// 标记——这条默认值就是守那份兼容。event 行本就只在 verbose 出现，不在此重复。
import { describe, expect, it } from 'vitest';
import type { EventEnvelope } from '../../api/core/events';
import { rowFromEvent } from '../../state/transcript/rows';
import type { ApprovalRow, CompressedRow, SummaryRow } from '../../state/transcript/rows';
import { TranscriptRow } from './TranscriptRow';
import { interact, mount } from '../../test/render';

function envelope(type: string, payload: unknown): EventEnvelope {
  return { v: 1, seq: 1, id: 'evt-1', ts: 1_700_000_000_000, session: 'sess-1', type, payload };
}

function approvalRow(): ApprovalRow {
  const row = rowFromEvent(
    envelope('approval/request', { approvalId: 'a1', callId: 'call-xyz', tool: 'shell', args: { cmd: 'ls' } }),
  );
  if (row === null || row.kind !== 'approval') throw new Error('expected an approval row');
  return row;
}

function compressedRow(): CompressedRow {
  const row = rowFromEvent(
    envelope('context/compressed', { blockId: 'b'.repeat(32), from: 12, to: 40, summary: 's', messages: 29 }),
  );
  if (row === null || row.kind !== 'compressed') throw new Error('expected a compressed row');
  return row;
}

describe('TranscriptRow debug markers by detail', () => {
  it('不传 detail 默认 verbose：审批调用 id 与压缩序号都画', () => {
    const approval = mount(<TranscriptRow row={approvalRow()} />);
    expect(approval.container.textContent).toContain('call-xyz');
    approval.unmount();

    const compressed = mount(<TranscriptRow row={compressedRow()} />);
    expect(compressed.container.textContent).toContain('摘要已替换 序号 12..40（29 条记录）');
    expect(compressed.container.textContent).toContain('bbbbbbbb');
    compressed.unmount();
  });

  it('brief/standard 收起审批调用 id，但留审批事实', () => {
    for (const detail of ['brief', 'standard'] as const) {
      const view = mount(<TranscriptRow row={approvalRow()} detail={detail} />);
      expect(view.container.textContent).not.toContain('call-xyz');
      expect(view.container.textContent).toContain('shell');
      expect(view.container.textContent).toContain('待处理');
      view.unmount();
    }
  });

  it('brief/standard 压缩提示去序号与块 id，只留事实与条数', () => {
    for (const detail of ['brief', 'standard'] as const) {
      const view = mount(<TranscriptRow row={compressedRow()} detail={detail} />);
      expect(view.container.textContent).toContain('摘要已替换（29 条记录）');
      expect(view.container.textContent).not.toContain('序号');
      expect(view.container.textContent).not.toContain('bbbbbbbb');
      view.unmount();
    }
  });

  it('verbose 压缩提示保留序号范围与块 id', () => {
    const view = mount(<TranscriptRow row={compressedRow()} detail="verbose" />);
    expect(view.container.textContent).toContain('摘要已替换 序号 12..40（29 条记录）');
    expect(view.container.textContent).toContain('bbbbbbbb');
    view.unmount();
  });

  it('缺少摘要的压缩块：精简档只说缺少摘要与条数，不画序号', () => {
    const row = rowFromEvent(
      envelope('context/compressed', { blockId: 'b'.repeat(32), from: 12, to: 40, messages: 29 }),
    );
    if (row === null || row.kind !== 'compressed') throw new Error('expected a compressed row');
    const view = mount(<TranscriptRow row={row} detail="brief" />);
    expect(view.container.textContent).toContain('缺少摘要（29 条记录）');
    expect(view.container.textContent).not.toContain('序号');
    expect(view.container.textContent).toContain('不完整');
    view.unmount();
  });

  it('compaction/summary 走 CompactionItem：默认收起，点开才读摘要', () => {
    const row = rowFromEvent(
      envelope('compaction/summary', { summary: '旧对话的摘要', replaces: { from: 2, to: 9 } }),
    );
    if (row === null || row.kind !== 'summary') throw new Error('expected a summary row');
    const summary: SummaryRow = row;
    const view = mount(<TranscriptRow row={summary} />);
    expect(view.container.textContent).toContain('上下文压缩');
    expect(view.container.textContent).not.toContain('旧对话的摘要');
    const button = view.container.querySelector('[class*="compactionButton"]');
    if (button === null) throw new Error('expected the compaction card');
    interact(() => { button.dispatchEvent(new MouseEvent('click', { bubbles: true })); });
    expect(view.container.textContent).toContain('旧对话的摘要');
    view.unmount();
  });
});

// events-v1.md §4.0.15：思考是独立披露，画在正文前面，收起时只给首行预览。
// 这条走的是真路径（行 → assistantBlocksOf → AssistantMarkdown → ReasoningRow），
// 不是直接渲染 ReasoningRow——钉的是「接上了」而不是「组件存在」。
describe('助手行的思考披露', () => {
  it('思考在正文上面，收起只预览首行，展开才给细节', () => {
    const row = rowFromEvent(
      envelope('assistant/message', { text: '这是答案', reasoning: '**先查日志**\n第二行细节' }),
    );
    if (row === null || row.kind !== 'assistant') throw new Error('expected assistant row');
    const view = mount(<TranscriptRow row={row} />);
    const text = view.container.textContent ?? '';
    expect(text).toContain('思考过程');
    expect(text).toContain('先查日志');
    expect(text).toContain('这是答案');
    expect(text).not.toContain('第二行细节');
    const head = view.container.querySelector('[data-variant="think"] button');
    if (head === null) throw new Error('expected the reasoning disclosure');
    interact(() => head.dispatchEvent(new MouseEvent('click', { bubbles: true })));
    expect(view.container.textContent).toContain('第二行细节');
    view.unmount();
  });

  it('没有思考的助手行不画披露', () => {
    const row = rowFromEvent(envelope('assistant/message', { text: '只有答案' }));
    if (row === null || row.kind !== 'assistant') throw new Error('expected assistant row');
    const view = mount(<TranscriptRow row={row} />);
    expect(view.container.querySelector('[data-variant="think"]')).toBeNull();
    expect(view.container.textContent).toContain('只有答案');
    view.unmount();
  });
});
