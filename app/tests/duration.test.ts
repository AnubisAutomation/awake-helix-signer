// The "how long to authorize" slider's arithmetic: the website's clock (not
// the device's), whole days, clamping to the website's range, the estimate,
// the too-long warning, and the request a slider move sends.
import { autoCalls, DAY, daysOf, durationOf, durationRequest, longStop, runsIn, serverNow, stopIndex, stopsOf, tooLong, untilOf } from "../src/duration";
import type { EditorPlan } from "../src/editor";

const NOW = 1_796_200_000;

function plan(extra: Partial<NonNullable<EditorPlan["bounds"]>> = {}, validUntil = NOW + 30 * DAY): EditorPlan {
  return {
    validUntil,
    remainingCalls: 120,
    bounds: {
      now: NOW,
      validUntil: { min: NOW + 3600, max: NOW + 90 * DAY, default: NOW + 30 * DAY, defaultDays: 30, fullCallsUntil: NOW + 85 * DAY + 600 },
      remainingCalls: { min: 2, max: 4096, default: 120 },
      runsPerDay: 2,
      oneRun: false,
      ...extra,
    },
    rules: [
      { index: 0, method: "approve", unit: "DAI", decimals: 18, maxPerCall: "10", maxPerDay: "10" },
      { index: 1, method: "participate", unit: "DAI", decimals: 18, maxPerCall: "10", maxPerDay: "20" },
    ],
  };
}

describe("the website's clock", () => {
  it("moves on from bounds.now by the time since the plan arrived, whatever the device clock says", () => {
    // The device clock is an hour behind the website: only the elapsed time counts.
    const device = NOW - 3600;
    expect(serverNow(NOW, device, device + 90)).toBe(NOW + 90);
    // A device clock that jumps back never moves the website's clock back.
    expect(serverNow(NOW, device, device - 50)).toBe(NOW);
    const window = durationOf(plan(), device, device + 600)!;
    expect(window.now).toBe(NOW + 600);
  });

  it("gives no slider for a website without its clock or with an empty range", () => {
    expect(durationOf(plan({ now: undefined }), NOW, NOW)).toBeNull();
    expect(durationOf({ ...plan(), bounds: undefined }, NOW, NOW)).toBeNull();
    expect(durationOf(plan({ validUntil: { min: NOW + 3600, max: NOW + 7200 } }), NOW, NOW)).toBeNull();
    expect(durationOf(null, NOW, NOW)).toBeNull();
    expect(autoCalls(plan())).toBe(true);
    expect(autoCalls(plan({ now: undefined }))).toBe(false);
  });
});

describe("days and expiry", () => {
  it("ranges from the first whole day (at least 1) to the last whole day of the website's range", () => {
    const window = durationOf(plan(), NOW, NOW)!;
    expect([window.minDays, window.maxDays]).toEqual([1, 90]);
    // A minimum of 36 hours from now: the first whole day is 2.
    const later = durationOf(plan({ validUntil: { min: NOW + 36 * 3600, max: NOW + 90 * DAY - 1 } }), NOW, NOW)!;
    expect([later.minDays, later.maxDays]).toEqual([2, 89]);
  });

  it("starts at the plan's days and rounds an expiry to whole days", () => {
    const window = durationOf(plan(), NOW, NOW + 120)!;
    expect(daysOf(NOW + 30 * DAY, window)).toBe(30);
    expect(daysOf(NOW + 30 * DAY + 13 * 3600, window)).toBe(31);
    // Two minutes after the plan arrived the last whole day within the range is the 89th.
    expect(daysOf(NOW + 400 * DAY, window)).toBe(89);
    expect(daysOf(NOW, window)).toBe(1);
  });

  it("turns days into an expiry from the website's clock, within its range", () => {
    const window = durationOf(plan(), NOW - 10, NOW - 10 + 45.7)!; // 45.7 s after the plan arrived
    expect(untilOf(60, window)).toBe(NOW + 45 + 60 * DAY);
    expect(untilOf(90, window)).toBe(NOW + 90 * DAY); // clamped to the maximum
    expect(untilOf(0, window)).toBe(NOW + 3600); // clamped to the minimum
    expect(untilOf(2.4, window)).toBe(NOW + 45 + 2 * DAY);
  });
});

describe("half a year to 10 years (0.7.6)", () => {
  const days = (from: number, to: number) => Array.from({ length: to - from + 1 }, (_, index) => from + index);

  it("moves day by day up to 90 days, then to the long stops the website allows", () => {
    // A website that offers 90 days (to any signer before 0.7.6): days only.
    expect(stopsOf(durationOf(plan(), NOW, NOW)!)).toEqual(days(1, 90));
    // Ten years (3653 days): half a year, 1, 3, 5 and 10 years after the 90th day, even a while after the plan arrived.
    const ten = durationOf(plan({ validUntil: { min: NOW + 3600, max: NOW + 3653 * DAY } }), NOW, NOW + 600)!;
    expect(stopsOf(ten)).toEqual([...days(1, 90), 182, 365, 1096, 1826, 3652]);
    // A shorter range keeps the stops within it.
    expect(stopsOf(durationOf(plan({ validUntil: { min: NOW + 3600, max: NOW + 400 * DAY } }), NOW, NOW)!)).toEqual([...days(1, 90), 182, 365]);
    expect(untilOf(3652, ten)).toBe(NOW + 600 + 3652 * DAY);
  });

  it("places any days on the nearest stop and names the long ones", () => {
    const stops = [...days(1, 90), 182, 365, 1096, 1826, 3652];
    expect(stops[stopIndex(30, stops)]).toBe(30);
    expect(stops[stopIndex(200, stops)]).toBe(182);
    expect(stops[stopIndex(300, stops)]).toBe(365);
    expect(stops[stopIndex(9999, stops)]).toBe(3652);
    expect(longStop(182)).toEqual({ days: 182, years: 0.5 });
    expect(longStop(3652)).toEqual({ days: 3652, years: 10 });
    expect(longStop(90)).toBeNull();
  });
});

describe("estimate and warning", () => {
  it("estimates the runs in the period, never fewer than one", () => {
    const window = durationOf(plan(), NOW, NOW)!;
    expect(runsIn(30, window)).toBe(60);
    expect(runsIn(28, durationOf(plan({ runsPerDay: 1 / 7 }), NOW, NOW)!)).toBe(4);
    expect(runsIn(1, durationOf(plan({ runsPerDay: 1 / 7 }), NOW, NOW)!)).toBe(1);
    expect(runsIn(30, durationOf(plan({ runsPerDay: 24 }), NOW, NOW)!)).toBe(720);
    // A one-run bot (and a website without the rate): no estimate.
    expect(runsIn(7, durationOf(plan({ runsPerDay: 0, oneRun: true }), NOW, NOW)!)).toBeNull();
    expect(runsIn(7, durationOf(plan({ runsPerDay: undefined }), NOW, NOW)!)).toBeNull();
  });

  it("warns past the last expiry the recommended calls cover, naming the whole days that fit", () => {
    const window = durationOf(plan(), NOW, NOW)!;
    expect(tooLong(untilOf(85, window), window)).toBeNull();
    expect(tooLong(untilOf(86, window), window)).toBe(85);
    expect(tooLong(untilOf(90, window), durationOf(plan({ validUntil: { min: NOW + 3600, max: NOW + 90 * DAY } }), NOW, NOW)!)).toBeNull();
  });
});

describe("the request of a slider move", () => {
  const fields = { date: "", time: "", zone: "Local", calls: "500", rules: [{ maxPerCall: "12", maxPerDay: "12" }, { maxPerCall: "10", maxPerDay: "20" }] };

  it("leaves the call count to the website unless it was set by hand, and keeps typed caps", () => {
    const shown = plan();
    expect(durationRequest(shown, fields, NOW + 60 * DAY, false)).toEqual({
      validUntil: NOW + 60 * DAY,
      rules: [{ index: 0, maxPerCall: "12", maxPerDay: "12" }, { index: 1, maxPerCall: "10", maxPerDay: "20" }],
    });
    expect(durationRequest(shown, fields, NOW + 60 * DAY, true).remainingCalls).toBe(500);
    // A malformed field: the plan's value is sent instead.
    const typo = { ...fields, calls: "5OO", rules: [{ maxPerCall: "x", maxPerDay: "12" }, fields.rules[1]] };
    const request = durationRequest(shown, typo, NOW + DAY, true);
    expect(request.remainingCalls).toBe(120);
    expect(request.rules[0]).toEqual({ index: 0, maxPerCall: "10", maxPerDay: "10" });
    expect(durationRequest(shown, null, NOW + DAY, false)).toEqual({
      validUntil: NOW + DAY,
      rules: [{ index: 0, maxPerCall: "10", maxPerDay: "10" }, { index: 1, maxPerCall: "10", maxPerDay: "20" }],
    });
  });
});
