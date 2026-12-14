// Spec section 7 members list rows: link with latency, and the muted icon (also for a local mute).
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import type { RoomMember } from '../lib/room';
import { MembersPanel } from './MembersPanel';

afterEach(cleanup);

const member = (id: number, name: string, extra: Partial<RoomMember> = {}): RoomMember => ({
  id,
  name,
  isHost: id === 0,
  isYou: false,
  connected: true,
  link: 'direct',
  media: 'ready',
  buffering: false,
  tracksInSync: true,
  chatMuted: false,
  permissions: { canPlayPause: true, canSeek: true, canChangeMedia: false, canChangeSpeed: false },
  words: null,
  torrent: null,
  wait: null,
  ...extra,
});

describe('members list rows', () => {
  it('shows the latency next to direct and relayed links only', () => {
    render(
      <MembersPanel
        viewerIsHost
        onAction={() => {}}
        members={[
          member(0, 'Host', { isYou: true, link: null }),
          member(1, 'Ana', { rttMs: 42 }),
          member(2, 'Ben', { link: 'relayed', rttMs: 118 }),
          member(3, 'Cy', { link: 'reconnecting', connected: false, rttMs: 70 }),
        ]}
      />,
    );
    const links = screen.getAllByTestId('member-link').map((e) => e.textContent);
    expect(links).toEqual(['Direct · 42 ms', 'Relayed · 118 ms', 'Reconnecting...']);
  });

  it('a member muted locally gets the muted icon with a name', () => {
    render(<MembersPanel viewerIsHost={false} onAction={() => {}} members={[member(0, 'Host'), member(1, 'Ana')]} />);
    expect(screen.queryByLabelText('Muted by you')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Actions for Ana' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'Mute locally' }));
    expect(screen.getByLabelText('Muted by you')).toBeTruthy();
  });
});

describe('co-hosts (ADR 0017)', () => {
  it('the main host makes a member a host after a confirmation; badges show Host and Main host', () => {
    const sent: unknown[] = [];
    render(
      <MembersPanel
        viewerIsHost
        onAction={(a) => sent.push(a)}
        members={[member(0, 'Hana', { isYou: true, link: null }), member(1, 'Ana'), member(2, 'Ben', { cohost: true })]}
      />,
    );
    expect(screen.getAllByTestId('host-badge')).toHaveLength(2);
    expect(screen.getAllByTestId('main-host-badge')).toHaveLength(1);
    fireEvent.click(screen.getByRole('button', { name: 'Actions for Ana' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'Make host' }));
    expect(sent).toEqual([]);
    expect(screen.getByTestId('host-confirm').textContent).toContain('Make Ana a host?');
    fireEvent.click(screen.getByRole('button', { name: 'Confirm' }));
    expect(sent).toEqual([{ type: 'setCoHost', member: 1, on: true }]);
    fireEvent.click(screen.getByRole('button', { name: 'Actions for Ben' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'Remove host status' }));
    fireEvent.click(screen.getByRole('button', { name: 'Confirm' }));
    expect(sent[1]).toEqual({ type: 'setCoHost', member: 2, on: false });
  });

  it('a co-host sees forbidden actions disabled with the reason', () => {
    const sent: unknown[] = [];
    render(
      <MembersPanel
        viewerIsHost
        viewerIsMain={false}
        onAction={(a) => sent.push(a)}
        members={[member(0, 'Hana'), member(1, 'Me', { isYou: true, cohost: true, link: null }), member(2, 'Ben', { cohost: true }), member(3, 'Cy')]}
      />,
    );
    for (const name of ['Hana', 'Ben']) {
      fireEvent.click(screen.getByRole('button', { name: `Actions for ${name}` }));
      for (const item of ['Kick', 'Ban for this session', 'Mute in chat', 'Permissions...']) {
        const el = screen.getByRole('menuitem', { name: item }) as HTMLButtonElement;
        expect(el.disabled, `${name}: ${item}`).toBe(true);
        expect(el.title).toBe('Hosts cannot act on the main host or other hosts.');
      }
      fireEvent.click(screen.getByRole('button', { name: `Actions for ${name}` }));
    }
    fireEvent.click(screen.getByRole('button', { name: 'Actions for Cy' }));
    const make = screen.getByRole('menuitem', { name: 'Make host' }) as HTMLButtonElement;
    expect(make.disabled).toBe(true);
    expect(make.title).toBe('Only the main host can make or remove hosts.');
    expect((screen.getByRole('menuitem', { name: 'Hand over main host' }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(screen.getByRole('menuitem', { name: 'Kick' }));
    expect(sent).toEqual([{ type: 'kick', member: 3 }]);
  });

  it('Make host is disabled once the co-host limit is reached', () => {
    render(
      <MembersPanel
        viewerIsHost
        cohostLimit={1}
        onAction={() => {}}
        members={[member(0, 'Hana', { isYou: true, link: null }), member(1, 'Ana', { cohost: true }), member(2, 'Ben')]}
      />,
    );
    fireEvent.click(screen.getByRole('button', { name: 'Actions for Ben' }));
    const make = screen.getByRole('menuitem', { name: 'Make host' }) as HTMLButtonElement;
    expect(make.disabled).toBe(true);
    expect(make.title).toContain('already has 1 host');
  });
});
