// Roadmap item 36: the distracting-app warning, decided per category
// productivity level. Pure module — the page supplies the newest
// recorded activity (the `get_current_activity` command) and this
// decides whether the warning fires.
//
// The warning fires only for a category whose level is exactly
// `"distracting"`: `"productive"` and `"neutral"` are fine, and a row
// without a category has had no judgement made about it — warning then
// would punish apps the user never classified. An **idle** row never
// fires either: the user is away from the keyboard, whatever app is
// technically in front.

import type { CurrentActivity } from "$lib/services/activityDataService";

/** Whether the current activity should raise the focus-page warning. */
export function isDistractingActivity(
  activity: CurrentActivity | null | undefined
): boolean {
  if (!activity) return false;
  if (activity.isIdle) return false;
  return activity.productivityLevel === "distracting";
}