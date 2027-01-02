// The stopwatch. The host counts; this page counts on from what it said last.
import { useEffect, useRef } from "preact/hooks";
import type { ClockPress } from "./gen/ClockPress";
import { Button } from "@plutos/app/components/Button";
import { watchText } from "./entry";
import { Figures, Page, RowText, useNext, Words } from "./parts";
import type { Clock } from "./state";

export function Stopwatch({ clock }: { clock: Clock }) {
  const { runs, elapsed_ms, laps } = clock.view.stopwatch;
  const elapsed = elapsed_ms + (runs ? Math.max(0, Date.now() - clock.since) : 0);
  useNext(runs ? 100 - (elapsed % 100) : null);

  // The button that was pressed has the keyboard, so what it did is said.
  const before = useRef({ runs, laps: laps.length });
  useEffect(() => {
    const was = before.current;
    before.current = { runs, laps: laps.length };
    const lap = laps.at(-1);
    if (lap !== undefined && laps.length > was.laps) clock.speak(`Lap ${laps.length}: ${watchText(lap)}`);
    else if (was.runs && !runs) clock.speak(`Stopped at ${watchText(elapsed_ms)}`);
  }, [runs, laps.length]);

  const press = (what: ClockPress, then?: (reply: unknown, move: (to: string) => void) => void) =>
    clock.ask("stopwatch", { call: "clock_stopwatch", args: { press: what } }, then);
  const rest = elapsed - laps.reduce((sum, ms) => sum + ms, 0);
  return (
    <Page
      title="Stopwatch"
      foot={
        <>
          <div class="actions">
            <Button primary data-at="start" data-pap-key="clock.stopwatch.start" onClick={() => press(runs ? "stop" : "start")}>
              {runs ? "Stop" : "Start"}
            </Button>
            {runs ? (
              <Button data-pap-key="clock.stopwatch.lap" onClick={() => press("lap")}>
                Lap
              </Button>
            ) : (
              elapsed > 0 && (
                <Button data-pap-key="clock.stopwatch.reset" onClick={() => press("reset", (_, move) => move("start"))}>
                  Reset
                </Button>
              )
            )}
          </div>
          <Words clock={clock} at="stopwatch" />
        </>
      }
    >
      <Figures text={watchText(elapsed)} timer />
      <div class="sentence">
        <p>It keeps counting when you close the window.</p>
      </div>
      {laps.length > 0 && (
        <ul role="list" class="rows apart" aria-label="Laps">
          <li class="row">
            <div class="row-text">
              <RowText time={watchText(rest)} name={`Lap ${laps.length + 1}`} />
            </div>
          </li>
          {laps
            .map((ms, i) => (
              <li key={i} class="row off">
                <div class="row-text">
                  <RowText time={watchText(ms)} name={`Lap ${i + 1}`} />
                </div>
              </li>
            ))
            .reverse()}
        </ul>
      )}
    </Page>
  );
}
