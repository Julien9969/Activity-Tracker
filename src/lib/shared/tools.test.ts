import { describe, expect, it } from "vitest";
import { daysInMonth } from "./tools";

describe("daysInMonth", () => {
  it("returns 31 for long months", () => {
    expect(daysInMonth(2026, 1)).toBe(31);
    expect(daysInMonth(2026, 3)).toBe(31);
    expect(daysInMonth(2026, 12)).toBe(31);
  });

  it("returns 30 for short months", () => {
    expect(daysInMonth(2026, 4)).toBe(30);
    expect(daysInMonth(2026, 6)).toBe(30);
  });

  it("returns 29 for February in a leap year", () => {
    expect(daysInMonth(2024, 2)).toBe(29);
  });

  it("returns 28 for February in a common year", () => {
    expect(daysInMonth(2026, 2)).toBe(28);
  });

  it("applies the full leap-year rule (century years)", () => {
    // 1900 and 2100 are not leap years; 2000 is.
    expect(daysInMonth(1900, 2)).toBe(28);
    expect(daysInMonth(2100, 2)).toBe(28);
    expect(daysInMonth(2000, 2)).toBe(29);
  });
});