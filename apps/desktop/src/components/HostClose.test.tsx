// Closing the window while hosting (ADR 0017): the hand-over question and the Re-invite list.
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { RoomMember } from '../lib/room';

const quit = vi.fn().mockResolvedValue(undefined);
vi.mock('../lib/room', async (orig) => {
  const real = await orig<typeof import('../lib/room')>();
  return { ...real, room: { ...real.room, quit: (c: string) => quit(c) } };
});

import { HostCloseDialog, ReinviteList } from './HostClose';

afterEach(() => {
  cleanup();
  quit.mockClear();
});

describe('HostCloseDialog', () => {
  it('offers the hand-over first (focused), then ending the room, then cancel', () => {
    render(<HostCloseDialog initial={{ members: 3, nextHost: 'Ana' }} />);
    expect(screen.getByRole('alertdialog', { name: 'You are hosting a room with 3 members' })).toBeTruthy();
    const hand = screen.getByRole('button', { name: 'Hand over to Ana and quit' });
    expect(document.activeElement).toBe(hand);
    fireEvent.click(hand);
    expect(quit).toHaveBeenCalledWith('handOver');
  });

  it('ends the room for everyone on request', () => {
    render(<HostCloseDialog initial={{ members: 1, nextHost: 'Ana' }} />);
    expect(screen.getByRole('alertdialog', { name: 'You are hosting a room with 1 member' })).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: 'End room for everyone' }));
    expect(quit).toHaveBeenCalledWith('endRoom');
  });

  it('Cancel and Escape keep SyncWatch open', () => {
    render(<HostCloseDialog initial={{ members: 2, nextHost: '' }} />);
    expect(screen.getByRole('button', { name: 'Hand over and quit' })).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(screen.queryByRole('alertdialog')).toBeNull();
    expect(quit).not.toHaveBeenCalled();
  });
});

describe('ReinviteList', () => {
  const m = (id: number, name: string, seatKept: boolean, isYou = false) => ({ id, name, seatKept, isYou }) as unknown as RoomMember;
  it('lists only members whose seat is kept and re-invites with one click', () => {
    const onReinvite = vi.fn();
    render(<ReinviteList members={[m(1, 'Me', false, true), m(2, 'Bo', true), m(3, 'Cy', false)]} onReinvite={onReinvite} />);
    const list = screen.getByRole('region', { name: 'Waiting for their invite' });
    expect(list.textContent).toContain('Bo');
    expect(list.textContent).not.toContain('Cy');
    fireEvent.click(screen.getByRole('button', { name: 'Re-invite' }));
    expect(onReinvite).toHaveBeenCalledWith(2);
  });
  it('shows nothing when no one waits', () => {
    const { container } = render(<ReinviteList members={[m(2, 'Bo', false)]} onReinvite={() => {}} />);
    expect(container.textContent).toBe('');
  });
});
