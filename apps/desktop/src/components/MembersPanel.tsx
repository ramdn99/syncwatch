import { useState } from 'react';
import type { LinkState, MediaText, Perms, RoomAction, RoomMember } from '../lib/room';
import { memberColors } from '../theme/tokens';
import { Icon, type IconName } from '../ui/icons';
import { ROOM_TEXT } from '../strings/room';

const CONN_TEXT: Record<LinkState, string> = {
  connecting: 'Connecting...',
  authenticating: 'Verifying...',
  direct: 'Direct',
  relayed: 'Relayed',
  reconnecting: 'Reconnecting...',
};
const CONN_COLOR: Record<LinkState, string> = {
  connecting: 'text-muted',
  authenticating: 'text-muted',
  direct: 'text-success',
  relayed: 'text-info',
  reconnecting: 'text-warning',
};
const CONN_ICON: Partial<Record<LinkState, IconName>> = {
  direct: 'direct',
  relayed: 'relayed',
  reconnecting: 'reconnecting',
};
const MEDIA_ICON: Partial<Record<MediaText, IconName>> = {
  ready: 'ready',
  verifying: 'buffering',
  missing: 'missingFile',
  mismatch: 'mismatch',
  downloading: 'downloading',
  declined: 'ban',
  unavailable: 'warning',
};
const MEDIA_TEXT: Record<MediaText, string> = {
  none: 'No video yet',
  ready: 'Ready',
  verifying: 'Verifying file...',
  missing: 'Missing file',
  mismatch: 'File differs',
  downloading: 'Downloading',
  declined: 'Declined',
  unavailable: 'Unavailable',
};

const PERM_LABELS: [keyof Perms, string][] = [
  ['canPlayPause', 'Play and pause'],
  ['canSeek', 'Seek'],
  ['canChangeSpeed', 'Change speed'],
  ['canChangeMedia', 'Change source'],
];

export function MembersPanel({
  members,
  viewerIsHost,
  onAction,
  invites = false,
  onReinvite,
  viewerIsMain,
  cohostLimit = null,
}: {
  members: RoomMember[];
  /** The viewer has host powers (the main host or a co-host). */
  viewerIsHost: boolean;
  onAction: (a: RoomAction) => void;
  /** The room uses manual invites: a dropped member gets "Re-invite". */
  invites?: boolean;
  onReinvite?: (member: number) => void;
  /** The viewer is the main host (default: viewerIsHost). */
  viewerIsMain?: boolean;
  /** Most co-hosts at once (null = no limit). */
  cohostLimit?: number | null;
}) {
  const isMain = viewerIsMain ?? viewerIsHost;
  const cohosts = members.filter((m) => m.cohost).length;
  const limitReached = cohostLimit != null && cohostLimit > 0 && cohosts >= cohostLimit;
  const [confirm, setConfirm] = useState<{ id: number; kind: 'make' | 'remove' | 'main' } | null>(null);
  const [menuFor, setMenuFor] = useState<number | null>(null);
  const [permsFor, setPermsFor] = useState<number | null>(null);
  const [locallyMuted, setLocallyMuted] = useState<Set<number>>(new Set());

  const act = (a: RoomAction) => {
    setMenuFor(null);
    onAction(a);
  };

  return (
    <ul className="space-y-1 p-2" aria-label="Members">
      {members.map((m) => {
        // A host (main or co-host) as the target: co-hosts may not act on it (ADR 0017).
        const targetIsHost = m.isHost || !!m.cohost;
        const guard = !isMain && targetIsHost ? ROOM_TEXT.notOnHosts : undefined;
        const ask = (kind: 'make' | 'remove' | 'main') => (setMenuFor(null), setConfirm({ id: m.id, kind }));
        const items: { label: string; danger?: boolean; disabled?: string; run: () => void }[] = viewerIsHost
          ? [
              {
                label: 'Permissions...',
                disabled: guard ?? (m.cohost ? ROOM_TEXT.hostsHaveAll : undefined),
                run: () => (setMenuFor(null), setPermsFor((v) => (v === m.id ? null : m.id))),
              },
              { label: m.chatMuted ? 'Unmute in chat' : 'Mute in chat', disabled: guard, run: () => act({ type: 'muteChat', member: m.id, muted: !m.chatMuted }) },
              ...(isMain && invites && !m.connected && onReinvite ? [{ label: 'Re-invite...', run: () => (setMenuFor(null), onReinvite(m.id)) }] : []),
              m.cohost
                ? { label: ROOM_TEXT.removeHost, disabled: isMain ? undefined : ROOM_TEXT.onlyMainPromotes, run: () => ask('remove') }
                : {
                    label: ROOM_TEXT.makeHost,
                    disabled: !isMain ? ROOM_TEXT.onlyMainPromotes : m.isHost ? ROOM_TEXT.notOnHosts : limitReached ? ROOM_TEXT.cohostLimit(cohosts) : undefined,
                    run: () => ask('make'),
                  },
              { label: ROOM_TEXT.handOverMain, disabled: isMain ? (m.connected ? undefined : 'They are not connected.') : ROOM_TEXT.onlyMainPromotes, run: () => ask('main') },
              { label: 'Kick', danger: true, disabled: guard, run: () => act({ type: 'kick', member: m.id }) },
              { label: 'Ban for this session', danger: true, disabled: guard, run: () => act({ type: 'ban', member: m.id }) },
            ]
          : [
              {
                label: locallyMuted.has(m.id) ? 'Unmute locally' : 'Mute locally',
                run: () => {
                  const muted = !locallyMuted.has(m.id);
                  setLocallyMuted((s) => {
                    const n = new Set(s);
                    if (muted) n.add(m.id);
                    else n.delete(m.id);
                    return n;
                  });
                  act({ type: 'localMute', member: m.id, muted });
                },
              },
            ];
        return (
          <li key={m.id} className="relative rounded-md px-2 py-1.5 hover:bg-elevated">
            <div className="flex items-center gap-2">
              <span className="h-2.5 w-2.5 shrink-0 rounded-full" style={{ background: memberColors[m.id % memberColors.length] }} aria-hidden />
              <span className="truncate font-medium">
                {m.name}
                {m.isYou && <span className="text-muted"> (you)</span>}
              </span>
              {(m.isHost || m.cohost) && (
                <span className="inline-flex items-center gap-0.5 rounded bg-accent px-1 text-[10px] font-bold uppercase text-on-accent" data-testid="host-badge">
                  <Icon name="host" size="xs" />
                  {ROOM_TEXT.hostBadge}
                </span>
              )}
              {m.isHost && (
                <span className="text-[10px] text-muted" data-testid="main-host-badge">
                  {ROOM_TEXT.mainHostBadge}
                </span>
              )}
              {locallyMuted.has(m.id) && (
                <span className="text-muted" title="Muted by you: their messages are hidden on your screen">
                  <Icon name="mutedByYou" label="Muted by you" />
                </span>
              )}
              {m.chatMuted && (
                <span className="text-muted" title="Muted in chat">
                  <Icon name="chatMuted" label="Muted in chat" />
                </span>
              )}
              {!m.isYou && (
                <button
                  type="button"
                  className="ml-auto rounded px-1.5 text-muted hover:bg-surface hover:text-text"
                  aria-label={`Actions for ${m.name}`}
                  aria-haspopup="menu"
                  aria-expanded={menuFor === m.id}
                  title={`Actions for ${m.name}`}
                  onClick={() => setMenuFor((v) => (v === m.id ? null : m.id))}
                >
                  <Icon name="more" />
                </button>
              )}
            </div>
            <div className="mt-0.5 flex flex-wrap gap-x-3 pl-4.5 text-xs">
              {m.seatKept && (
                <span className="text-warning" data-testid="member-seat-kept">
                  Disconnected · seat kept
                </span>
              )}
              {!m.isYou && m.link && (
                <span className={`inline-flex items-center gap-1 ${CONN_COLOR[m.link]}`} data-testid="member-link">
                  {CONN_ICON[m.link] && <Icon name={CONN_ICON[m.link]!} size="xs" />}
                  {CONN_TEXT[m.link]}
                  {m.rttMs != null && (m.link === 'direct' || m.link === 'relayed') && <span className="tabular">{` · ${m.rttMs} ms`}</span>}
                </span>
              )}
              <span
                className={`inline-flex items-center gap-1 ${m.media === 'ready' || m.media === 'none' ? 'text-muted' : m.media === 'missing' || m.media === 'mismatch' ? 'text-danger' : 'text-warning'}`}
              >
                {MEDIA_ICON[m.media] && <Icon name={MEDIA_ICON[m.media]!} size="xs" />}
                {MEDIA_TEXT[m.media]}
              </span>
              {m.media !== 'none' && <span className={m.tracksInSync ? 'text-muted' : 'text-warning'}>{m.tracksInSync ? 'Tracks in sync' : 'Tracks differ'}</span>}
            </div>
            {viewerIsHost && m.words && (
              <p className="mt-0.5 pl-4.5 text-xs text-muted" title="Ask this person to read their four words: they must match these.">
                Verify: <span className="font-brand text-text">{m.words.join(' ')}</span>
              </p>
            )}
            {menuFor === m.id && (
              <div role="menu" className="absolute right-2 top-8 z-10 w-48 rounded-md border border-border bg-elevated py-1 shadow-lg">
                {items.map((it) => (
                  <button
                    key={it.label}
                    type="button"
                    role="menuitem"
                    disabled={it.disabled != null}
                    aria-disabled={it.disabled != null}
                    title={it.disabled}
                    className={`block w-full px-3 py-1.5 text-left hover:bg-surface disabled:cursor-not-allowed disabled:opacity-50 ${it.danger ? 'text-danger' : ''}`}
                    onClick={it.run}
                  >
                    {it.label}
                  </button>
                ))}
              </div>
            )}
            {confirm?.id === m.id && (
              <div role="alertdialog" aria-labelledby={`confirm-${m.id}`} className="mt-2 rounded-md border border-border bg-surface p-2 text-xs" data-testid="host-confirm">
                <p id={`confirm-${m.id}`} className="font-medium text-text">
                  {confirm.kind === 'make' ? ROOM_TEXT.confirmMakeHost(m.name) : confirm.kind === 'remove' ? ROOM_TEXT.confirmRemoveHost(m.name) : ROOM_TEXT.confirmHandOver(m.name)}
                </p>
                <p className="mt-1 text-muted">
                  {confirm.kind === 'make' ? ROOM_TEXT.confirmMakeHostText : confirm.kind === 'remove' ? ROOM_TEXT.confirmRemoveHostText : ROOM_TEXT.confirmHandOverText}
                </p>
                <div className="mt-2 flex gap-2">
                  <button
                    type="button"
                    className="rounded bg-accent px-2 py-0.5 font-semibold text-on-accent"
                    onClick={() => {
                      setConfirm(null);
                      onAction(confirm.kind === 'main' ? { type: 'makeHost', member: m.id } : { type: 'setCoHost', member: m.id, on: confirm.kind === 'make' });
                    }}
                  >
                    {ROOM_TEXT.confirm}
                  </button>
                  <button type="button" className="rounded px-2 py-0.5 text-muted hover:text-text" onClick={() => setConfirm(null)}>
                    {ROOM_TEXT.cancel}
                  </button>
                </div>
              </div>
            )}
            {viewerIsHost && permsFor === m.id && (
              <fieldset className="mt-2 space-y-1 rounded-md border border-border bg-surface p-2 text-xs">
                <legend className="px-1 text-muted">Permissions for {m.name}</legend>
                {PERM_LABELS.map(([k, label]) => (
                  <label key={k} className="flex items-center gap-2">
                    <input
                      type="checkbox"
                      className="accent-[#E8A33D]"
                      checked={m.permissions[k]}
                      onChange={(e) => onAction({ type: 'setPermissions', member: m.id, permissions: { ...m.permissions, [k]: e.target.checked } })}
                    />
                    {label}
                  </label>
                ))}
              </fieldset>
            )}
          </li>
        );
      })}
    </ul>
  );
}
