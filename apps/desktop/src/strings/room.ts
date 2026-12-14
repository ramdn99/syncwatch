// User-facing text for room size, hosts and succession (Milestone 9). One place, so the user
// guide and the app say the same thing.

/** The member limits a host can choose (mirror of crates/protocol limits::MEMBER_LIMITS). */
export const MEMBER_LIMITS = [2, 4, 8, 12, 16] as const;
export type MemberLimit = (typeof MEMBER_LIMITS)[number];
export const DEFAULT_MEMBER_LIMIT: MemberLimit = 12;

export const ROOM_TEXT = {
  memberLimitLabel: 'Room size (you count as one)',
  memberLimitHelp: 'New people are refused once the room is full. Lowering it never removes anyone.',
  memberLimitWarning: 'More members need a faster connection and computer',
  /** Tooltip on a size below the people already in the room. */
  belowCurrent: (seats: number) => `${seats} people already have a seat (including anyone who dropped and may come back). Choose ${seats} or more.`,
  membersOf: (n: number, max: number) => `${n} of ${max}`,
  membersOfLong: (n: number, max: number) => `Members: ${n} of ${max}`,
  roomFull: 'The room is full.',
  // --- hosts and succession (ADR 0017) ---
  hostIs: (name: string) => `${name} is now the host`,
  nextHost: (name: string) => `Next host if the host leaves: ${name}`,
  hostCloseTitle: (n: number) => `You are hosting a room with ${n} ${n === 1 ? 'member' : 'members'}`,
  hostCloseText: 'Closing SyncWatch ends your part in the room. Hand it over so everyone can keep watching.',
  handOverAndQuit: (name: string) => (name ? `Hand over to ${name} and quit` : 'Hand over and quit'),
  endForEveryone: 'End room for everyone',
  cancel: 'Cancel',
  waitingForNewHost: (host: string, mins: number) =>
    `The host left and ${host} is the host now, but your connection to ${host} could not be made in time. Waiting for the new host to invite you: paste their invite in Join a room. Your seat is kept for ${mins} ${mins === 1 ? 'minute' : 'minutes'}.`,
  roomMoved: (host: string) =>
    `The room moved to ${host}. You were away (connection lost) and ${host} became the host. To watch again, ask ${host} for an invite: you join as a member.`,
  lostAllMembers: 'You lost all members. Someone else has probably taken over: ask them for a new invite.',
  reinviteTitle: 'Waiting for their invite',
  reinviteHelp: 'These members dropped out (their seat is kept). Re-invite makes an invite only that member can use.',
  reinvite: 'Re-invite',
  graceLabel: 'Next host takes over after',
  graceHelp:
    'When the host disappears (crash, lost connection), the next host in line takes over after this much silence; the second in line after twice as long. A host who closes SyncWatch normally hands over at once.',
  askBeforeClose: 'Ask before closing while hosting',
  askBeforeCloseHelp: 'Off: closing SyncWatch while hosting hands the room to the next host without asking.',
  // --- co-hosts (ADR 0017) ---
  makeHost: 'Make host',
  removeHost: 'Remove host status',
  handOverMain: 'Hand over main host',
  hostBadge: 'Host',
  mainHostBadge: 'Main host',
  confirmMakeHost: (name: string) => `Make ${name} a host?`,
  confirmMakeHostText:
    'Hosts can change tracks and files, permissions, chat settings, the lock and the member limit, mute, kick and ban members, and change the source. They cannot act on you or other hosts, and they take over first if you leave.',
  confirmRemoveHost: (name: string) => `Remove ${name}'s host status?`,
  confirmRemoveHostText: 'They become a member again with their own permissions.',
  confirmHandOver: (name: string) => `Hand the main host role to ${name}?`,
  confirmHandOverText: 'You stay in the room as a host. In invite rooms only the next host in line can take over.',
  confirm: 'Confirm',
  onlyMainPromotes: 'Only the main host can make or remove hosts.',
  notOnHosts: 'Hosts cannot act on the main host or other hosts.',
  hostsHaveAll: 'Hosts have every permission.',
  cohostLimit: (n: number) => `The room already has ${n} ${n === 1 ? 'host' : 'hosts'} besides you (Settings, Room defaults).`,
  maxCohostsLabel: 'Most co-hosts',
  maxCohostsHelp: 'How many members you can make hosts at once. 0 = no limit beyond the member limit.',
} as const;
