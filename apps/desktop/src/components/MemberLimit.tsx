import { MEMBER_LIMITS, ROOM_TEXT } from '../strings/room';
import { Icon } from '../ui/icons';

/**
 * The room size choice (2, 4, 8, 12 or 16, the host counts as one), used in Settings > Room
 * defaults, the Create room dialog and the live Host controls. Sizes below `seats` (people with
 * a seat now, kept seats included) are disabled with a tooltip: the room never shrinks below
 * the people already in it.
 */
export function MemberLimitSelect({
  value,
  onChange,
  seats = 0,
  testId = 'member-limit',
  compact = false,
}: {
  value: number;
  onChange: (n: number) => void;
  seats?: number;
  testId?: string;
  compact?: boolean;
}) {
  return (
    <div className={compact ? 'space-y-1 text-xs' : 'space-y-1 text-sm'}>
      <p className="flex items-center gap-1 text-[11px] text-warning" data-testid={`${testId}-warning`}>
        <Icon name="warning" />
        {ROOM_TEXT.memberLimitWarning}
      </p>
      <label className="flex items-center gap-2">
        <span className="text-muted">{ROOM_TEXT.memberLimitLabel}</span>
        <select
          value={value}
          data-testid={testId}
          aria-label={ROOM_TEXT.memberLimitLabel}
          onChange={(e) => onChange(Number(e.target.value))}
          className="rounded border border-border bg-surface px-1 py-0.5 text-text"
        >
          {MEMBER_LIMITS.map((n) => {
            const below = n < seats;
            return (
              <option key={n} value={n} disabled={below} title={below ? ROOM_TEXT.belowCurrent(seats) : undefined}>
                {n}
              </option>
            );
          })}
        </select>
      </label>
      {seats > 0 && MEMBER_LIMITS.some((n) => n < seats) && (
        <p className="text-[11px] text-muted" data-testid={`${testId}-below`}>
          {ROOM_TEXT.belowCurrent(seats)}
        </p>
      )}
      {!compact && <p className="text-xs text-muted">{ROOM_TEXT.memberLimitHelp}</p>}
    </div>
  );
}
