import { describe, expect, it } from 'vitest';
import { endText, formatCode } from './room';

describe('room helpers', () => {
  it('formats room codes as XXXX-XXXX', () => {
    expect(formatCode('K7QM4XRP')).toBe('K7QM-4XRP');
    expect(formatCode(null)).toBe('');
  });

  it('explains every way a room can end, and stays quiet for a normal leave', () => {
    expect(endText({ kind: 'left' })).toBeNull();
    expect(endText({ kind: 'kicked', banned: true })).toMatch(/banned/);
    expect(endText({ kind: 'refused', reason: 'locked' })).toMatch(/locked/);
    expect(endText({ kind: 'refused', reason: 'full' })).toMatch(/full/);
    expect(endText({ kind: 'refused', reason: 'version' })).toMatch(/different version of SyncWatch/);
    expect(endText({ kind: 'authRejected', reason: 'TooManyAttempts' })).toMatch(/Too many/);
    // Admit into a full room: the host still connects and refuses before the handshake.
    expect(endText({ kind: 'authRejected', reason: 'Full' })).toBe('The room is full.');
    expect(endText({ kind: 'roomFull' })).toBe('The room is full.');
    // Succession (ADR 0017).
    expect(endText({ kind: 'waitingForNewHost', host: 'Ana', seatKeepSecs: 300 })).toMatch(/Waiting for the new host to invite you.*5 minutes/);
    expect(endText({ kind: 'roomMoved', host: 'Ana' })).toMatch(/^The room moved to Ana\./);
    expect(endText({ kind: 'lostAllMembers' })).toBe(
      'You lost all members. Someone else has probably taken over: ask them for a new invite.',
    );
    expect(endText({ kind: 'hostNotVerified' })).toMatch(/could not be verified/);
    expect(endText({ kind: 'noSuchRoom' })).toMatch(/no room/);
    expect(endText({ kind: 'error', message: 'x' })).toBe('x');
  });
});
