// The second language is not a fallback chain: every key the UI can ask for
// must have a non-empty English value that is not still Chinese. The source
// scan (`scripts/audit-strings2.mjs`) proves there is no CJK literal outside
// this table; this test proves the table itself covers every key.
import { describe, expect, it } from 'vitest';
import { getLocale, loadEnglish, setLocale, statsCountText, t, tables } from './i18n';

// The English table lives in its own chunk, so every test that reads it (or
// switches to it) has to wait for that chunk once. This is the whole cost of
// the split: `setLocale` is async now, and nothing else moved.
await loadEnglish();

const CJK = /[\u4e00-\u9fff]/;

describe('i18n table', () => {
  it('has the same keys in Chinese and English', () => {
    expect(Object.keys(tables.en).sort()).toEqual(Object.keys(tables.zh).sort());
  });

  it('translates every Chinese value that contains CJK', () => {
    const untranslated = Object.entries(tables.en)
      .filter(([key, value]) => CJK.test(tables.zh[key] ?? '') && (value.trim() === '' || CJK.test(value)))
      .map(([key]) => key);
    expect(untranslated).toEqual([]);
  });

  it('keeps an English label for every non-empty key', () => {
    for (const [key, zh] of Object.entries(tables.zh)) {
      if (zh.trim() === '') continue; // an intentional empty prefix is not a missing label
      const value = tables.en[key] ?? '';
      expect(value.trim(), key).not.toBe('');
    }
  });

  it('translates the Morrow shell chrome and its count grammar', async () => {
    const previous = getLocale();
    try {
      await setLocale('en');
      expect(t('morrow.preview.title')).toBe('Morrow preview');
      expect(t('morrow.sidebar.new')).toBe('New chat');
      expect(t('morrow.sidebar.teams.one', { v1: '1' })).toBe('1 board');
      expect(t('morrow.sidebar.teams.many', { v1: '2' })).toBe('2 boards');
      expect(t('morrow.status.live')).toBe('Connected');
      expect(t('morrow.composer.send')).toBe('Send');
      await setLocale('zh');
      expect(t('morrow.preview.title')).toBe('Morrow 预览');
      expect(t('morrow.sidebar.teams.one', { v1: '1' })).toBe('1 块');
    } finally {
      await setLocale(previous);
    }
  });

  it('translates the empty-goal headline and the turn-done line', async () => {
    const previous = getLocale();
    try {
      await setLocale('en');
      expect(t('task.noGoal')).toBe('No goal recorded yet');
      expect(t('task.activity.done')).toBe('This turn is done; changes are ready to inspect');
    } finally {
      await setLocale(previous);
    }
  });

  it('pluralizes both counts in the stats pill', async () => {
    const previous = getLocale();
    try {
      await setLocale('en');
      expect(statsCountText(1, 1)).toBe('1 turn · 1 step');
      expect(statsCountText(2, 3)).toBe('2 turns · 3 steps');
    } finally {
      await setLocale(previous);
    }
  });

  it('keeps turn-row punctuation in the active language', async () => {
    const previous = getLocale();
    try {
      await setLocale('en');
      expect(t('row.turn.number', { turn: 1 })).toBe('Turn 1');
      expect(t('row.turn.reason', { reason: 'error' })).toBe(' (error)');
      await setLocale('zh');
      expect(t('row.turn.number', { turn: 1 })).toBe('第 1 轮');
      expect(t('row.turn.reason', { reason: 'error' })).toBe('（error）');
    } finally {
      await setLocale(previous);
    }
  });

  it('uses the active language between process labels', async () => {
    const previous = getLocale();
    try {
      await setLocale('en');
      expect(t('message.stepProcess.comma')).toBe(', ');
      expect(t('message.stepProcess.joinTwo', { first: 'Web search', second: 'read file' })).toBe(
        'Web search, read file',
      );
      await setLocale('zh');
      expect(t('message.stepProcess.comma')).toBe('、');
      expect(t('message.stepProcess.joinTwo', { first: '联网搜索', second: '读取文件' })).toBe(
        '联网搜索、读取文件',
      );
    } finally {
      await setLocale(previous);
    }
  });
});
