// 行模型 → DSH 节点契约的适配器判据：形状转换不改投影语义。
import { describe, expect, it } from 'vitest';
import { assistantBlocksOf, userContentOf } from './chatNodes';
import { rowFromEvent } from './rows';
import type { EventEnvelope } from '../../api/core/events';

function envelope(type: string, payload: unknown): EventEnvelope {
  return { v: 1, seq: 1, id: 'evt-1', ts: 1_700_000_000_000, session: 'sess-1', type, payload };
}

describe('chatNodes 适配器', () => {
  it('助手文本整块进 text 块，流式标记不进节点（由组件 prop 承担）', () => {
    const row = rowFromEvent(envelope('assistant/message', { text: '你好' }));
    if (row === null || row.kind !== 'assistant') throw new Error('expected assistant row');
    expect(assistantBlocksOf(row)).toEqual([{ kind: 'text', text: '你好' }]);
  });

  it('思考排正文前面，且空正文不出空块', () => {
    const row = rowFromEvent(envelope('assistant/message', { text: '答案', reasoning: '想一想' }));
    if (row === null || row.kind !== 'assistant') throw new Error('expected assistant row');
    expect(assistantBlocksOf(row)).toEqual([
      { kind: 'reasoning', text: '想一想' },
      { kind: 'text', text: '答案' },
    ]);

    const thoughtOnly = rowFromEvent(envelope('assistant/message', { text: '', reasoning: '只想没说' }));
    if (thoughtOnly === null || thoughtOnly.kind !== 'assistant') throw new Error('expected assistant row');
    expect(assistantBlocksOf(thoughtOnly)).toEqual([{ kind: 'reasoning', text: '只想没说' }]);
  });

  it('用户行只转文本；附件卡片等投影层保留 name/bytes 再接', () => {
    const row = rowFromEvent(envelope('user/message', { text: '看这个', attachments: [{ name: 'a.png', bytes: 10 }] }));
    if (row === null || row.kind !== 'user') throw new Error('expected user row');
    const content = userContentOf(row);
    expect(content.text).toBe('看这个');
    expect(content.attachments).toEqual([]);
    expect(content.extraBlocks).toEqual([]);
  });
});
