// What rings, and what was missed: a white bar at the top of the main screen, over everything,
// full-screen windows too. The host sends
// `ringing`: the alarms and timers that ring, alarms first, and a sentence for each one that was
// missed, which makes no sound and stays until OK. More than one thing makes it a card with rows.
// With nothing left the host closes the window.
//
// - The card never takes the keyboard. Super+P puts it here (`keyboard_focus`), on the first Stop;
//   Esc gives it back and stops nothing (the host sees Esc first, in case this page is stuck).
// - The assistant can't press it: the card is protected (lib/protect.ts).
// - A name is the person's own text, a text node only.
import { render } from "preact";
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import "../../lib/base.css";
import { startMotion } from "../../lib/motion";
import "./ringing.css";
import { call, on } from "../../lib/bridge";
import { AppIcon } from "../../lib/components/AppIcon";
import { Button } from "../../lib/components/Button";
import { LATER, useAnswers } from "../../lib/ringing";
import type { RingingView } from "../../gen/RingingView";
import type { RingView } from "../../gen/RingView";

/** Room below the card for its shadow. */
const SHADOW = 94;

/** "Alarm, 7:00, Yoga." */
const aloud = (r: RingView) => `${[r.label, r.time, r.name].filter(Boolean).join(", ")}.`;

function Ringing() {
  const [{ rings, missed }, setView] = useState<RingingView>({ rings: [], missed: [] });
  const cardRef = useRef<HTMLDivElement>(null);
  const firstRef = useRef<HTMLButtonElement>(null);
  /** Whether the host gave the card the keyboard. */
  const held = useRef(false);
  const shown = JSON.stringify([rings, missed]);
  const { armed, error, send } = useAnswers(shown);
  const count = rings.length + missed.length;
  const empty = count === 0;

  useEffect(() => {
    const letGo = () => {
      held.current = false;
      if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
    };
    const offs = [
      // Nothing left: the card stays as it was while its window goes.
      on("ringing", (v) => {
        if (v.rings.length + v.missed.length > 0) setView(v);
      }),
      on("keyboard_focus", () => {
        held.current = true;
        firstRef.current?.focus();
      }),
      on("keyboard_released", letGo),
    ];
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      letGo();
      call({ call: "surface_release_keyboard" }).catch(() => undefined);
    };
    window.addEventListener("keydown", onKey);
    call({ call: "surface_set_input_rects", args: { rects: [] } }).catch(() => undefined);
    call({ call: "surface_ready" }).catch(() => undefined);
    return () => {
      offs.forEach((off) => off());
      window.removeEventListener("keydown", onKey);
    };
  }, []);

  // The button that had the keyboard went with its row.
  useLayoutEffect(() => {
    if (held.current && !cardRef.current?.contains(document.activeElement)) firstRef.current?.focus();
  }, [shown]);

  // Where the card takes clicks (where it rests, not where its way in has it now), and the height
  // it needs.
  useLayoutEffect(() => {
    const card = cardRef.current;
    if (!card) return;
    const report = () => {
      const rect = { x: card.offsetLeft, y: card.offsetTop, width: card.offsetWidth, height: card.offsetHeight };
      call({ call: "surface_set_input_rects", args: { rects: [rect] } }).catch(() => undefined);
      call({ call: "surface_request_height", args: { px: rect.y + rect.height + SHADOW } }).catch(() => undefined);
    };
    const sizes = new ResizeObserver(report);
    sizes.observe(card);
    return () => sizes.disconnect();
  }, [empty]);

  const answer = (id: number, how: (typeof LATER)["alarm"]["answer"]) =>
    send({ call: "ringer_answer", args: { id, answer: how } });
  const icon = count === 1 && <AppIcon class="icon" name="Clock" icon="org.pikkoos.Clock" />;

  return (
    <>
      {!empty && (
        <div
          class={count === 1 ? "card one" : "card"}
          ref={cardRef}
          data-pikko-protected=""
          role="region"
          aria-label="Alarms and timers"
        >
          {rings.length > 0 && (
            <ul class="rings">
              {rings.map((r, i) => (
                <li class="row" key={r.id}>
                  <p class="what" id={`ring-${r.id}`}>
                    {icon}
                    <span class="name" dir="auto">
                      {r.name ?? r.label}
                    </span>{" "}
                    <span class="time">{r.time}</span>
                  </p>
                  <div class="answers">
                    <Button
                      busy={!armed}
                      aria-describedby={`ring-${r.id}`}
                      onClick={() => answer(r.id, LATER[r.kind].answer)}
                    >
                      {LATER[r.kind].words}
                    </Button>
                    <Button
                      primary={i === 0}
                      class={i === 0 ? undefined : "soft"}
                      btnRef={i === 0 ? firstRef : undefined}
                      busy={!armed}
                      aria-describedby={`ring-${r.id}`}
                      onClick={() => answer(r.id, "stop")}
                    >
                      Stop
                    </Button>
                  </div>
                </li>
              ))}
            </ul>
          )}
          {missed.length > 0 && (
            <div class="row missed">
              <div class="what">
                {icon}
                <ul>
                  {missed.map((m) => (
                    <li key={m.id}>{m.text}</li>
                  ))}
                </ul>
              </div>
              <Button
                class="soft"
                btnRef={rings.length === 0 ? firstRef : undefined}
                busy={!armed}
                onClick={() => send({ call: "ringer_dismiss", args: { ids: missed.map((m) => m.id) } })}
              >
                OK
              </Button>
            </div>
          )}
          <p class="error" role="alert">
            {error}
          </p>
        </div>
      )}
      {/* There before anything is said, so a screen reader hears the change. */}
      <p class="sr-only" role="alert">
        {rings.length > 0 && `${rings.map(aloud).join(" ")} Press Super and P to answer.`}
      </p>
      <p class="sr-only" role="status">
        {missed.map((m) => m.text).join(" ")}
        {missed.length > 0 && rings.length === 0 && " Press Super and P, then Enter, to close this."}
      </p>
    </>
  );
}

startMotion();
const root = document.getElementById("root");
if (root) {
  render(<Ringing />, root);
}
