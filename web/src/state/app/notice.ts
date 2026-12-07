// One live quota notice for the whole frame. It lives outside the Chat panel
// because a quota failure is a property of the account, not of a transcript.
import { useSyncExternalStore } from 'react';
import type { ApiError } from '../../api/core/client';
import type { QuotaNoticeCode, QuotaNoticeState } from '../../vendor/chat/contract/slots';

let current: QuotaNoticeState | null = null;
let nextSeq = 1;
const listeners = new Set<() => void>();

function emit(): void {
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function snapshot(): QuotaNoticeState | null {
  return current;
}

/** The vendor host's selector hook: one notice, selected by the caller. */
export function useQuotaNotice<T>(selector: (state: QuotaNoticeState | null) => T): T {
  return selector(useSyncExternalStore(subscribe, snapshot, snapshot));
}

export function dismissNotice(): void {
  if (current === null) return;
  current = null;
  emit();
}

/** Keep an open notice open; the vendor host calls this while a pointer is inside. */
export function keepNoticeOpen(): () => void {
  return () => {};
}

/**
 * A 429/402 or a code naming a quota is a quota notice; every other failure
 * belongs to the call site that made it and must not raise a frame-wide toast.
 */
export function noteApiFailure(error: ApiError): void {
  const code = error.code.toUpperCase();
  const quota = error.status === 429 || error.status === 402 || code.includes('QUOTA');
  if (!quota) return;
  const kind: QuotaNoticeCode = code.includes('ACCOUNT') || code.includes('CREDIT')
    ? 'ACCOUNT_QUOTA'
    : 'QUOTA';
  current = { code: kind, seq: nextSeq };
  nextSeq += 1;
  emit();
}
