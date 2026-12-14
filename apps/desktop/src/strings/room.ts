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
} as const;
