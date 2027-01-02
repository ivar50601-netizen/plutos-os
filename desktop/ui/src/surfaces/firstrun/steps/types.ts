import type { FirstRunView } from "../../../gen/FirstRunView";

/** What every step gets: the host's view and a way to make a call and see its refusal. */
export type StepProps = {
  view: FirstRunView;
  /** Runs a call; a refusal is said on the screen in words. */
  run(p: Promise<unknown>): void;
};

/** One tabbable choice among several (a radio group): arrows move and pick.
 * Right to left (`rtl`), the next choice is on the left: Left moves to it and
 * Right goes back. Up, Down, Home and End are the same either way. */
export function arrowTarget(key: string, i: number, n: number, rtl = false): number | null {
  const forward = rtl ? "ArrowLeft" : "ArrowRight";
  const backward = rtl ? "ArrowRight" : "ArrowLeft";
  if (key === forward || key === "ArrowDown") return (i + 1) % n;
  if (key === backward || key === "ArrowUp") return (i - 1 + n) % n;
  if (key === "Home") return 0;
  if (key === "End") return n - 1;
  return null;
}

/** Whether the group a choice sits in is laid out right to left. */
export function inRtl(choice: EventTarget | null): boolean {
  const group = choice instanceof Element ? choice.parentElement : null;
  return group !== null && getComputedStyle(group).direction === "rtl";
}
