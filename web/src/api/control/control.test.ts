// The control decoders, tested against the shapes the server can produce.
// These routes answer 202 before a model runs, so the decoder must not upgrade
// "accepted" into "finished" and must not accept a body without the one field
// that makes the action addressable.
import { describe, expect, it } from 'vitest';
import {
  parseInterruptReply,
  parsePromptReply,
  parseTeamDispatch,
  parseTeamLog,
  parseTeamRoster,
  parseTeamStop,
} from './control';

describe('parsePromptReply', () => {
  it('keeps the accepted child and the acceptance flag', () => {
    expect(parsePromptReply('agent-1', { child: 'agent-1', accepted: true })).toEqual({
      child: 'agent-1',
      accepted: true,
    });
  });

  it('does not turn a malformed answer into an acceptance', () => {
    expect(parsePromptReply('agent-1', null)).toEqual({ child: 'agent-1', accepted: false });
    expect(parsePromptReply('agent-1', { accepted: 'yes' })).toEqual({
      child: 'agent-1',
      accepted: false,
    });
  });
});

describe('parseInterruptReply', () => {
  it('reads requested rather than accepted', () => {
    expect(parseInterruptReply('agent-1', { child: 'agent-1', requested: true })).toEqual({
      child: 'agent-1',
      accepted: true,
    });
    expect(parseInterruptReply('agent-1', { child: 'agent-1', accepted: true })).toEqual({
      child: 'agent-1',
      accepted: false,
    });
  });
});

describe('parseTeamDispatch', () => {
  it('requires a board name and a finite pid', () => {
    expect(
      parseTeamDispatch({ team: 'reviewers', board: 'b-1', pid: 12, log: '/tmp/t.log' }),
    ).toEqual({ team: 'reviewers', board: 'b-1', pid: 12, log: '/tmp/t.log' });
    expect(parseTeamDispatch({ team: 'reviewers', pid: 12 })).toBeNull();
    expect(parseTeamDispatch({ team: 'reviewers', board: 'b-1', pid: '12' })).toBeNull();
  });
});

describe('parseTeamStop', () => {
  it('does not claim a stop without stopped:true', () => {
    expect(parseTeamStop('b-1', { board: 'b-1', stopped: true, requested: true })).toEqual({
      board: 'b-1',
      stopped: true,
      requested: true,
    });
    expect(parseTeamStop('b-1', { board: 'b-1', stopped: false, requested: true })).toEqual({
      board: 'b-1',
      stopped: false,
      requested: true,
    });
    expect(parseTeamStop('b-1', { board: 'b-1' })).toEqual({
      board: 'b-1',
      stopped: false,
      requested: false,
    });
    expect(parseTeamStop('b-1', null)).toEqual({
      board: 'b-1',
      stopped: false,
      requested: false,
    });
  });
});

describe('parseTeamRoster', () => {
  it('keeps names and member ids, and drops rows without a slug', () => {
    expect(
      parseTeamRoster({
        roots: ['C:/roster'],
        teams: [
          { slug: 'reviewers', name: 'Reviewers', description: 'read', members: ['alice', 7] },
          { name: 'no slug' },
        ],
      }),
    ).toEqual({
      roots: ['C:/roster'],
      teams: [{ slug: 'reviewers', name: 'Reviewers', description: 'read', members: ['alice'] }],
    });
  });

  it('turns a malformed roster into an empty one instead of throwing', () => {
    expect(parseTeamRoster(null)).toEqual({ roots: [], teams: [] });
    expect(parseTeamRoster({ teams: 'nope' })).toEqual({ roots: [], teams: [] });
  });
});

describe('parseTeamLog', () => {
  it('carries the truncation flag instead of pretending a clipped log is whole', () => {
    expect(parseTeamLog('b-1', { board: 'b-1', log: 'one\ntwo', truncated: true })).toEqual({
      board: 'b-1',
      log: 'one\ntwo',
      truncated: true,
    });
    expect(parseTeamLog('b-1', { log: 7 })).toEqual({ board: 'b-1', log: '', truncated: false });
  });
});
