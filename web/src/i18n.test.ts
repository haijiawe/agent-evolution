// The second language is not a fallback chain: every key the UI can ask for
// must have a non-empty English value that is not still Chinese. The source
// scan (`scripts/audit-strings2.mjs`) proves there is no CJK literal outside
// this table; this test proves the table itself covers every key.
import { describe, expect, it } from 'vitest';
import { getLocale, setLocale, statsCountText, t, tables } from './i18n';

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

  it('pluralizes both counts in the stats pill', () => {
    const previous = getLocale();
    try {
      setLocale('en');
      expect(statsCountText(1, 1)).toBe('1 turn · 1 step');
      expect(statsCountText(2, 3)).toBe('2 turns · 3 steps');
    } finally {
      setLocale(previous);
    }
  });

  it('keeps turn-row punctuation in the active language', () => {
    const previous = getLocale();
    try {
      setLocale('en');
      expect(t('row.turn.number', { turn: 1 })).toBe('Turn 1');
      expect(t('row.turn.reason', { reason: 'error' })).toBe(' (error)');
      setLocale('zh');
      expect(t('row.turn.number', { turn: 1 })).toBe('第 1 轮');
      expect(t('row.turn.reason', { reason: 'error' })).toBe('（error）');
    } finally {
      setLocale(previous);
    }
  });
});
