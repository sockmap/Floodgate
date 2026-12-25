import { describe, expect, it } from "vitest";
import { bytes, count, duration } from "./format";
import { linePath, niceCeiling, ticks } from "./scale";

describe("format", () => {
  it("shortens large counts only", () => {
    expect([0, 1234, 99_999, 1_250_000].map(count)).toEqual(["0", "1,234", "99,999", "1.3M"]);
  });

  it("writes bytes with binary units", () => {
    expect([0, 512, 1536, 10 * 1024 * 1024].map(bytes)).toEqual(["0 B", "512 B", "1.5 KiB", "10 MiB"]);
  });

  it("writes durations with at most two units", () => {
    const cases = [0, 0.5, 59, 60, 90, 3600, 3661, 86400, 90061];
    expect(cases.map(duration)).toEqual([
      "0 s",
      "0.5 s",
      "59 s",
      "1 min",
      "1 min 30 s",
      "1 h",
      "1 h 1 min",
      "1 d",
      "1 d 1 h",
    ]);
  });
});

describe("scale", () => {
  it("rounds the top of the axis up to a clean number", () => {
    expect([0, 1, 5, 37, 100, 101, 4200].map(niceCeiling)).toEqual([4, 4, 5, 40, 100, 200, 5000]);
  });

  it("only makes whole ticks", () => {
    for (const highest of [0, 3, 5, 9, 37, 120, 480, 9999]) {
      const ceiling = niceCeiling(highest);
      expect(ticks(ceiling).every((tick) => Number.isInteger(tick))).toBe(true);
      expect(ticks(ceiling).at(-1)).toBe(ceiling);
    }
  });

  it("draws one point per value", () => {
    expect(linePath([], Number, Number)).toBe("");
    expect(linePath([1, 2], (index) => index * 10, Number)).toBe("M0.0 1.0L10.0 2.0");
  });
});
