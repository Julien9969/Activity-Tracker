import { describe, expect, it } from "vitest";
import type { CurrentActivity } from "$lib/services/activityDataService";
import { isDistractingActivity } from "./warning";

function activity(
  overrides: Partial<CurrentActivity> = {}
): CurrentActivity {
  return {
    appName: "Code",
    isIdle: false,
    categoryName: "Work",
    productivityLevel: "productive",
    ...overrides,
  };
}

describe("isDistractingActivity", () => {
  it("fires only for the distracting productivity level", () => {
    expect(
      isDistractingActivity(
        activity({
          appName: "Twitter",
          categoryName: "Social",
          productivityLevel: "distracting",
        })
      )
    ).toBe(true);
  });

  it("stays quiet for productive and neutral categories", () => {
    expect(
      isDistractingActivity(
        activity({ productivityLevel: "productive" })
      )
    ).toBe(false);
    expect(
      isDistractingActivity(
        activity({ productivityLevel: "neutral" })
      )
    ).toBe(false);
  });

  it("stays quiet when the row has no category — no judgement was made", () => {
    expect(
      isDistractingActivity(
        activity({ categoryName: null, productivityLevel: null })
      )
    ).toBe(false);
  });

  it("matches the level exactly — the backend contract is lowercase", () => {
    expect(
      isDistractingActivity(
        activity({ productivityLevel: "Distracting" })
      )
    ).toBe(false);
    expect(
      isDistractingActivity(activity({ productivityLevel: "distracting " }))
    ).toBe(false);
  });

  it("never fires on an idle row — the user is away from the keyboard", () => {
    expect(
      isDistractingActivity(
        activity({
          appName: "Twitter",
          isIdle: true,
          productivityLevel: "distracting",
        })
      )
    ).toBe(false);
  });

  it("stays quiet when nothing is recorded yet", () => {
    expect(isDistractingActivity(null)).toBe(false);
    expect(isDistractingActivity(undefined)).toBe(false);
  });
});