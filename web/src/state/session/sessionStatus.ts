// The four status words the session header shows, derived from two stream flags
// and the session status. Extracted so the Morrow preview shell and the shipping
// SessionView cannot drift apart (docs/18 §6-W6 pointed at this file before it
// existed; the adapter was carrying a second copy until it did).

export type SessionStatus = 'connecting' | 'live' | 'resync' | 'ended';

/** Only the three fields the derivation reads, so callers pass what they have. */
export interface SessionStatusInput {
  connecting: boolean;
  needsResync: boolean;
  status: string;
}

export function sessionStatus(state: SessionStatusInput): SessionStatus {
  if (state.connecting) return 'connecting';
  if (state.needsResync) return 'resync';
  if (state.status === 'ended') return 'ended';
  return 'live';
}
