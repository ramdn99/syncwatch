// Debug builds only: co-host and hand-over window test ("cohost"), run by
// scripts/dev/two-windows.ps1 -Scenario cohost (3 windows, no mouse or keyboard input; ADR 0017).
//
// a (host) makes "Member B" a co-host. B uses its powers: it adds a subtitle file (it goes to the
// main host first, then to everyone), selects it for the room, locks and unlocks, sets the member
// limit, and is refused when it tries to kick the main host. Then a quits with "Hand over" (the
// call the close dialog makes): B, the first co-host, becomes the main host at once. Chat and
// playback work under B, and B's Close room ends the room for C.

import { invoke } from '@tauri-apps/api/core';
import type { Track } from '../lib/player';
import { room, type RoomState } from '../lib/room';
import { act, check, current, has, sleep, waitFor, type Report } from './scenario';

interface Snap {
  state: { fileLoaded: boolean; paused: boolean; timePos: number | null };
  tracks: Track[];
}
const snap = () => invoke<Snap>('snapshot');
let cid = 20_000;
const say = (text: string) => room.action({ type: 'chat', clientId: cid++, text: `zqx ${text}` });
const said = (text: string) => has(`zqx ${text}`);
const B = 'Member B';

async function waitSnap(label: string, pred: (s: Snap) => boolean, timeoutMs = 15_000): Promise<Snap> {
  const end = Date.now() + timeoutMs;
  for (;;) {
    const s = await snap();
    if (pred(s)) return s;
    if (Date.now() > end) throw new Error(`timed out waiting for: ${label}`);
    await sleep(100);
  }
}
const playing = (s: Snap) => s.state.fileLoaded && !s.state.paused;
const pausedAt = (s: Snap) => s.state.fileLoaded && s.state.paused;
const extSub = (s: Snap) => s.tracks.find((t) => t.kind === 'sub' && t.external) ?? null;
const me = (s: RoomState) => s.members.find((m) => m.isYou);
const hostName = (s: RoomState) => s.members.find((m) => m.isHost)?.name;

async function chooseAsMember(media: string) {
  await waitFor('choose-my-file panel', (s) => s.missingFile?.panelOpen === true, 30_000);
  await room.chooseFile(media);
  await waitFor('file verified', (s) => s.fileStatus === 'verified', 60_000);
}

export async function cohostHost(report: Report, media: string) {
  await waitFor('two members', (s) => s.phase === 'inRoom' && s.members.length === 3, 90_000);
  await room.setLocalMedia(media);
  await waitSnap('host file loaded', (s) => s.state.fileLoaded, 20_000);
  await waitFor('members ready', (s) => s.members.filter((m) => !m.isYou && m.media === 'ready').length === 2, 90_000);
  await check(report, 'the main host makes Member B a co-host', async () => {
    const b = (await current()).members.find((m) => m.name === B);
    if (!b) throw new Error('no Member B');
    await act({ type: 'setCoHost', member: b.id, on: true });
    await waitFor('B is a co-host', (s) => s.members.some((m) => m.name === B && m.cohost === true));
  });
  await act({ type: 'seek', ms: 120_000 });
  await act({ type: 'play' });
  await waitFor('B is done', said('cohost-powers-done'), 180_000);
  await check(report, "the main host's room shows the co-host's changes", async () => {
    const s = await current();
    if (!s.externals.some((e) => e.kind === 'sub')) throw new Error('no external subtitle in the room');
    if (s.maxMembers !== 8) throw new Error(`member limit ${s.maxMembers}`);
    if (s.locked) throw new Error('still locked');
    if (!s.members.some((m) => m.isYou && m.isHost)) throw new Error('lost the host role');
  });
  report(`TS handover_sent ${Date.now()}`);
  report('DONE');
  await sleep(500);
  // What "Hand over and quit" in the close dialog calls; the app exits.
  await room.quit('handOver');
  await sleep(600_000);
}

export async function cohostMember(report: Report, media: string, extras: string[]) {
  await waitFor('in the room', (s) => s.phase === 'inRoom' && s.members.some((m) => m.isHost), 90_000);
  await chooseAsMember(media);
  const mine = me(await current())?.name;
  if (mine === B) await asCoHost(report, extras);
  else await asMember(report);
}

async function asCoHost(report: Report, extras: string[]) {
  await check(report, 'B sees that it is a co-host', () => waitFor('co-host', (s) => s.isCoHost && !s.isHost, 60_000));
  await waitSnap('playing', playing, 60_000);
  await check(report, 'the co-host adds a subtitle file; it reaches the room through the main host', async () => {
    const r = await room.addExternal('sub', extras[0] ?? '', false, 'all');
    if (!r.added) throw new Error('not added');
    report(`TS stage_sent ${Date.now()}`);
    await waitSnap('external subtitle in the track list', (s) => extSub(s) !== null, 60_000);
    report(`TS stage_listed ${Date.now()}`);
  });
  await check(report, 'the co-host selects that subtitle for everyone', async () => {
    const t = extSub(await snap());
    await room.selectTrack('sub', t!.id);
    await waitSnap('selected', (s) => extSub(s)?.selected === true);
  });
  await check(report, 'the co-host locks and unlocks the room', async () => {
    await act({ type: 'lock', locked: true });
    await waitFor('locked', (s) => s.hostSettings?.locked === true && s.locked, 10_000);
    await act({ type: 'lock', locked: false });
    await waitFor('unlocked', (s) => s.hostSettings?.locked === false && !s.locked, 10_000);
  });
  await check(report, 'the co-host sets the member limit to 8', async () => {
    await act({ type: 'setMaxMembers', max: 8 });
    await waitFor('limit 8', (s) => s.maxMembers === 8, 10_000);
  });
  await check(report, 'the co-host cannot kick the main host', async () => {
    const h = (await current()).members.find((m) => m.isHost)!;
    await act({ type: 'kick', member: h.id }).catch(() => undefined);
    await sleep(2000);
    const s = await current();
    if (!s.members.some((m) => m.id === h.id && m.isHost)) throw new Error('the main host is gone');
    if (s.phase !== 'inRoom') throw new Error('B left the room');
  });
  await say('cohost-powers-done');
  await check(report, 'B becomes the main host when A quits with "Hand over"', async () => {
    await waitFor('main host', (s) => s.isHost && !s.members.some((m) => m.name === 'Host A'), 30_000);
    report(`TS handover_seen ${Date.now()}`);
  });
  await check(report, 'chat works both ways under B', async () => {
    await say('ho-from-host');
    await waitFor('member', said('ho-from-member'), 30_000);
  });
  await check(report, 'playback control works under B (pause)', async () => {
    await act({ type: 'pause' });
    await waitSnap('paused', pausedAt, 15_000);
  });
  await waitFor('C saw the pause', said('ho-paused'), 30_000);
  await check(report, "B's Close room ends the room", async () => {
    report(`TS close_sent ${Date.now()}`);
    await room.leave();
    await waitFor('left', (s) => s.phase !== 'inRoom', 10_000);
  });
}

async function asMember(report: Report) {
  await check(report, "C gets the co-host's subtitle file from the main host and its selection", async () => {
    await waitSnap('external subtitle selected', (s) => extSub(s)?.selected === true, 120_000);
    report(`TS stage_seen ${Date.now()}`);
  });
  await waitFor('B is done', said('cohost-powers-done'), 120_000);
  await check(report, 'C follows B after the hand-over', async () => {
    await waitFor('B is the host', (s) => s.phase === 'inRoom' && hostName(s) === B && !s.members.some((m) => m.name === 'Host A'), 30_000);
    report(`TS handover_seen ${Date.now()}`);
  });
  await check(report, 'chat works both ways under B', async () => {
    await waitFor('host', said('ho-from-host'), 30_000);
    await say('ho-from-member');
  });
  await check(report, "C follows B's pause", async () => {
    await waitSnap('paused', pausedAt, 20_000);
    await say('ho-paused');
  });
  await check(report, "B's Close room ends the room for C", async () => {
    const s = await waitFor('ended', (x) => x.ended !== null, 20_000);
    report(`TS close_seen ${Date.now()}`);
    if (s.ended?.kind !== 'roomClosed') throw new Error(`ended: ${s.ended?.kind}`);
  });
}
