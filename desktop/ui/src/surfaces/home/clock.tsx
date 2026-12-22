// Alarms and timers in the conversation: what one is, and two quiet buttons, "Change" (in
// Clock) and "Turn off". One of them has the ringer's sentence in its second line; with
// several, what is said stands above them.
//
// A row is what was true when it was said. Pressing a button asks the host, which looks first.
import { useEffect, useRef } from "preact/hooks";
import { Button } from "../../lib/components/Button";
import { type ClockRow, clockTitle } from "./model";

type Act = "change" | "turn_off";

type Props = {
  text: string;
  rows: ClockRow[];
  busy(row: ClockRow): string | undefined;
  onAct(row: ClockRow, act: Act): void;
};

export function ClockRows({ text, rows, busy, onAct }: Props) {
  const one = rows.length === 1 && !text.includes("\n");
  return (
    <div class="card row a">
      <div class="body">
        {!one && text && <p class="said" dir="auto">{text}</p>}
        <ul class="clock" aria-label="Alarms and timers">
          {rows.map((r) => (
            <Row key={`${r.kind}-${r.id}`} row={r} text={one ? text : ""} busy={busy(r)} onAct={(act) => onAct(r, act)} />
          ))}
        </ul>
      </div>
    </div>
  );
}

/** What stands in place of the buttons that have no use any more. */
function over(r: ClockRow): string {
  if (r.gone) return "Not there any more";
  if (r.stopped) return "Stopped";
  if (r.on) return "";
  return r.kind === "alarm" ? "Off" : "Stopped";
}

function Row({ row, text, busy, onAct }: { row: ClockRow; text: string; busy: string | undefined; onAct(act: Act): void }) {
  const changeRef = useRef<HTMLButtonElement>(null);
  const pressed = useRef(false);
  const is = over(row);
  // "Turn off" is gone when it has worked: the keyboard goes on from the button beside it, or from
  // where one types.
  useEffect(() => {
    if (!is || !pressed.current || document.activeElement !== document.body) return;
    (changeRef.current ?? document.querySelector<HTMLElement>(".composer input"))?.focus();
  }, [is]);
  const title = clockTitle(row);
  const ready = row.kind === "timer" ? row.when : "";
  // Two rows can look alike ("10 minute timer"): the name and the time tell them apart.
  const which = [title, row.name, ready].filter(Boolean).join(", ");
  return (
    <li>
      <div class="clock-text">
        <p class="clock-title">{title}</p>
        {(row.name || ready || text) && (
          <p class="quiet">
            {row.name && <bdi>{row.name}</bdi>}
            {row.name && (ready || text) && ". "}
            {[ready, text].filter(Boolean).join(". ")}
          </p>
        )}
      </div>
      <div class="clock-acts">
        {is && <span class="quiet">{is}</span>}
        {!row.gone && (row.on || row.kind === "alarm") && (
          <Button btnRef={changeRef} aria-label={`Change ${which}`} busy={busy === "change"} onClick={() => onAct("change")}>
            Change
          </Button>
        )}
        {!is && (
          <Button
            aria-label={`Turn off ${which}`}
            busy={busy === "turn_off"}
            onClick={() => {
              pressed.current = true;
              onAct("turn_off");
            }}
          >
            Turn off
          </Button>
        )}
      </div>
    </li>
  );
}
