import { useEffect, useRef, useState } from 'react';
import { onHostCloseRequested, room, type HostCloseRequest, type RoomMember } from '../lib/room';
import { ROOM_TEXT } from '../strings/room';
import { Icon } from '../ui/icons';

/**
 * Closing the window while hosting a room with members (ADR 0016): hand the room over to the
 * next host and quit (default), end it for everyone, or cancel. Shown only when the setting
 * "Ask before closing while hosting" is on; the native side decides.
 */
export function HostCloseDialog({ initial = null }: { initial?: HostCloseRequest | null }) {
  const [req, setReq] = useState<HostCloseRequest | null>(initial);
  const [busy, setBusy] = useState(false);
  const first = useRef<HTMLButtonElement>(null);
  useEffect(() => onHostCloseRequested((r) => setReq(r)), []);
  useEffect(() => {
    if (req) first.current?.focus();
  }, [req]);
  if (!req) return null;
  const choose = (c: 'handOver' | 'endRoom') => {
    setBusy(true);
    void room.quit(c).catch(() => setBusy(false));
  };
  return (
    <div
      className="fixed inset-0 z-[60] flex items-center justify-center bg-black/60 p-6"
      role="alertdialog"
      aria-modal="true"
      aria-labelledby="host-close-title"
      onKeyDown={(e) => {
        if (e.key === 'Escape' && !busy) setReq(null);
      }}
      data-testid="host-close-dialog"
    >
      <div className="w-[30rem] rounded-xl border border-border bg-elevated p-5 shadow-xl">
        <h2 id="host-close-title" className="font-brand text-lg font-bold">
          {ROOM_TEXT.hostCloseTitle(req.members)}
        </h2>
        <p className="mt-2 text-sm text-muted">{ROOM_TEXT.hostCloseText}</p>
        <div className="mt-5 flex flex-col gap-2">
          <button
            ref={first}
            type="button"
            disabled={busy}
            className="rounded-md bg-accent px-3 py-2 text-sm font-medium text-on-accent hover:bg-accent-hover disabled:opacity-60"
            onClick={() => choose('handOver')}
            data-testid="host-close-handover"
          >
            {ROOM_TEXT.handOverAndQuit(req.nextHost)}
          </button>
          <button
            type="button"
            disabled={busy}
            className="rounded-md border border-danger px-3 py-2 text-sm text-danger hover:bg-danger/10 disabled:opacity-60"
            onClick={() => choose('endRoom')}
            data-testid="host-close-end"
          >
            {ROOM_TEXT.endForEveryone}
          </button>
          <button type="button" disabled={busy} className="rounded-md px-3 py-2 text-sm text-muted hover:text-text disabled:opacity-60" onClick={() => setReq(null)} data-testid="host-close-cancel">
            {ROOM_TEXT.cancel}
          </button>
        </div>
      </div>
    </div>
  );
}

/** The new host's one-click list: members whose seat is kept, waiting for an invite. */
export function ReinviteList({ members, onReinvite }: { members: RoomMember[]; onReinvite: (member: number) => void }) {
  const waiting = members.filter((m) => !m.isYou && m.seatKept);
  if (waiting.length === 0) return null;
  return (
    <div className="border-t border-border p-3" role="region" aria-label={ROOM_TEXT.reinviteTitle} data-testid="reinvite-list">
      <h4 className="flex items-center gap-1.5 text-sm font-medium">
        <Icon name="invite" size="xs" />
        {ROOM_TEXT.reinviteTitle}
      </h4>
      <p className="mt-1 text-xs text-muted">{ROOM_TEXT.reinviteHelp}</p>
      <ul className="mt-2 space-y-1">
        {waiting.map((m) => (
          <li key={m.id} className="flex items-center justify-between gap-2 text-sm">
            <span className="truncate">{m.name}</span>
            <button type="button" className="rounded-md border border-border px-2 py-0.5 text-xs hover:border-accent" onClick={() => onReinvite(m.id)}>
              {ROOM_TEXT.reinvite}
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}
