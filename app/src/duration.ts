// "How long to authorize": the slider of a grant plan in whole days. The
// website's bounds say when they were computed (`bounds.now`, its clock), the
// allowed expiry range, the recommended days and call count, and how often
// the bot runs; everything here is computed against the website's clock
// (moved on by the time since the plan arrived), never the device's own.
import type { EditorPlan, EditorRule, Fields } from "./editor";
import { baseUnits, capLabel, parseCalls, type CustomizeRequest } from "./editor";

export const DAY = 86400;
/** Slider changes are sent to the website this long after the last move. */
export const DURATION_DEBOUNCE_MS = 400;

/** What the slider needs from a plan's bounds (a website without them: null, no slider). */
export interface DurationWindow {
  /** The website's clock now (Unix seconds). */
  now: number;
  /** The allowed expiry range (Unix seconds). */
  min: number;
  max: number;
  /** The slider's range in whole days. */
  minDays: number;
  maxDays: number;
  /** The recommended days (website default), if given. */
  defaultDays: number | null;
  /** Expiries after this may run out of calls before they end, if given. */
  fullCallsUntil: number | null;
  /** Runs per day for the estimate (0: a one-run bot), if given. */
  runsPerDay: number | null;
  oneRun: boolean;
}

const finite = (value: unknown): number | null => (typeof value === "number" && Number.isFinite(value) ? value : typeof value === "string" && value.trim() !== "" && Number.isFinite(Number(value)) ? Number(value) : null);

/** The website's clock now: its `now` moved on by the time since the plan arrived. */
export function serverNow(boundsNow: number, receivedAt: number, deviceNow: number): number {
  return boundsNow + Math.max(0, deviceNow - receivedAt);
}

/** The slider of a plan, or null when the website sends no clock or expiry range (older websites). */
export function durationOf(plan: EditorPlan | null | undefined, receivedAt: number, deviceNow: number): DurationWindow | null {
  const bounds = plan?.bounds;
  const boundsNow = finite(bounds?.now);
  const min = finite(bounds?.validUntil?.min);
  const max = finite(bounds?.validUntil?.max);
  if (boundsNow === null || min === null || max === null || max < min) return null;
  const now = serverNow(boundsNow, receivedAt, deviceNow);
  const minDays = Math.max(1, Math.ceil((min - now) / DAY));
  const maxDays = Math.floor((max - now) / DAY);
  if (maxDays < minDays) return null;
  return {
    now,
    min,
    max,
    minDays,
    maxDays,
    defaultDays: finite(bounds?.validUntil?.defaultDays),
    fullCallsUntil: finite(bounds?.validUntil?.fullCallsUntil),
    runsPerDay: finite(bounds?.runsPerDay),
    oneRun: bounds?.oneRun === true,
  };
}

/** The slider moves day by day up to this many days, then jumps to the long stops. */
export const DAILY_STOPS = 90;
/** Half a year, 1, 3, 5 and 10 years, in days (from 0.7.6; the website
 * offers more than 90 days only to a signer that declares it accepts them,
 * up to 3653 days: 10 years is a day short of it, so it stays within the
 * range while the website's clock moves on). */
export const LONG_STOPS: readonly { days: number; years: number }[] = [
  { days: 182, years: 0.5 },
  { days: 365, years: 1 },
  { days: 1096, years: 3 },
  { days: 1826, years: 5 },
  { days: 3652, years: 10 },
];
/** From this many days on, the slider says the grant is long-term (revoke it when no longer needed). */
export const LONG_TERM_DAYS = 365;

/** The slider's stops in days: each day up to `DAILY_STOPS`, then the long
 * stops within the range. */
export function stopsOf(window: DurationWindow): number[] {
  const stops: number[] = [];
  for (let day = window.minDays; day <= Math.min(window.maxDays, DAILY_STOPS); day += 1) stops.push(day);
  const last = stops.length ? stops[stops.length - 1] : window.minDays - 1;
  for (const stop of LONG_STOPS) if (stop.days > last && stop.days <= window.maxDays) stops.push(stop.days);
  if (stops.length === 0) stops.push(window.minDays);
  return stops;
}

/** The slider position of a number of days: the nearest stop. */
export function stopIndex(days: number, stops: number[]): number {
  let best = 0;
  for (let index = 1; index < stops.length; index += 1) if (Math.abs(stops[index] - days) < Math.abs(stops[best] - days)) best = index;
  return best;
}

/** The long stop a number of days is exactly, if any. */
export function longStop(days: number): { days: number; years: number } | null {
  return LONG_STOPS.find((stop) => stop.days === days) ?? null;
}

/** Whole days from now to an expiry, within the slider's range. */
export function daysOf(validUntil: number, window: DurationWindow): number {
  return Math.min(window.maxDays, Math.max(window.minDays, Math.round((validUntil - window.now) / DAY)));
}

/** The expiry of a number of days from now, within the allowed range (whole seconds). */
export function untilOf(days: number, window: DurationWindow): number {
  return Math.min(window.max, Math.max(window.min, Math.floor(window.now) + Math.round(days) * DAY));
}

/** About how many times the bot runs in that many days (null: no estimate). */
export function runsIn(days: number, window: DurationWindow): number | null {
  if (window.oneRun || window.runsPerDay === null || window.runsPerDay <= 0) return null;
  return Math.max(1, Math.round(window.runsPerDay * days));
}

/** The most days whose recommended calls still cover the whole period, when an expiry is beyond it; else null. */
export function tooLong(validUntil: number, window: DurationWindow): number | null {
  if (window.fullCallsUntil === null || validUntil <= window.fullCallsUntil) return null;
  return Math.max(1, Math.floor((window.fullCallsUntil - window.now) / DAY));
}

/** Whether the website re-plans the call count for an expiry by itself (it sends the clock). */
export function autoCalls(plan: EditorPlan | null | undefined): boolean {
  return finite(plan?.bounds?.now) !== null;
}

/** The caps as typed in the advanced settings when they parse, else the plan's. */
function caps(rules: EditorRule[], fields: Fields | null): CustomizeRequest["rules"] {
  return rules.map((rule, position) => {
    const typed = fields?.rules[position];
    const plain = { index: rule.index, maxPerCall: rule.maxPerCall, maxPerDay: rule.maxPerDay };
    if (!typed) return plain;
    try {
      baseUnits(typed.maxPerCall, rule.decimals, capLabel(position, "perCall"));
      baseUnits(typed.maxPerDay, rule.decimals, capLabel(position, "perDay"));
      return { index: rule.index, maxPerCall: typed.maxPerCall.trim(), maxPerDay: typed.maxPerDay.trim() };
    } catch {
      return plain;
    }
  });
}

/** The customize request of a slider move: the new expiry and the caps; the
 * call count only when the owner set it by hand (otherwise the website sets
 * the recommended count for that expiry). */
export function durationRequest(plan: EditorPlan, fields: Fields | null, validUntil: number, manualCalls: boolean): CustomizeRequest {
  const request: CustomizeRequest = { validUntil, rules: caps(plan.rules, fields) };
  if (manualCalls) {
    let calls = plan.remainingCalls;
    try {
      if (fields) calls = parseCalls(fields.calls);
    } catch {
      // A malformed count: keep the plan's.
    }
    request.remainingCalls = calls;
  }
  return request;
}
