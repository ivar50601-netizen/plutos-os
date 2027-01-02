// The notification history (board: Main), a panel at the top right of its
// screen, opened by the menu bar's clock or Super+N: every notification in
// memory, grouped by app (the app with the newest first), each with its
// actions and Dismiss, and Clear all. The host sends `history` when the
// panel opens and on every change; history is kept in memory only.
//
// The surface covers its screen's free area; everything outside the panel
// is a click catcher that closes it, as Esc does. Notification text is
// outside text: text nodes only (see Notification).
import { render } from "preact";
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import "@plutos/app/base.css";
import { startMotion } from "../../lib/motion";
import "../../lib/notification.css";
import "./history.css";
import { call, on } from "../../lib/bridge";
import type { AppGroup } from "../../gen/AppGroup";
import { Notification } from "@plutos/app/components/Notification";

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/** The ids of every card, in the order they are drawn. */
const order = (gs: AppGroup[]): number[] => gs.flatMap((g) => g.notifications.map((n) => n.id));

function History() {
  const [groups, setGroups] = useState<AppGroup[]>([]);
  const [notice, setNotice] = useState("");
  const panelRef = useRef<HTMLDivElement>(null);
  const titleRef = useRef<HTMLHeadingElement>(null);
  // After a dismiss, the card whose Dismiss takes the focus (null: the
  // heading, none left); undefined when nothing is to be focused.
  const focusNext = useRef<number | null | undefined>(undefined);

  // Dismissing a card takes away the button that had the focus: the focus
  // goes to the next card's Dismiss, or the one before when the last went.
  useLayoutEffect(() => {
    const id = focusNext.current;
    if (id === undefined) return;
    focusNext.current = undefined;
    const at = id === null ? -1 : order(groups).indexOf(id);
    const button = at < 0 ? null : panelRef.current?.querySelectorAll<HTMLButtonElement>(".note-dismiss")[at];
    (button ?? titleRef.current)?.focus();
  }, [groups]);

  useEffect(() => {
    const offs = [
      on("history", (d) => setGroups(d)),
    ];
    // The heading has the focus as it opens, so a screen reader says
    // what opened (the panel itself is never focused: Task 31).
    titleRef.current?.focus();
    call({ call: "surface_ready" }).catch(() => undefined);
    const escape = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        void call({ call: "surface_close" }).catch(() => undefined);
      }
    };
    document.addEventListener("keydown", escape);
    return () => {
      offs.forEach((off) => off());
      document.removeEventListener("keydown", escape);
    };
  }, []);

  const close = () => void call({ call: "surface_close" }).catch(() => undefined);

  const act = (id: number, action: string) => {
    setNotice("");
    call({ call: "notify_action", args: { id, action } }).catch((e: unknown) => setNotice(message(e)));
  };
  const dismiss = (id: number) => {
    const before = groups;
    const ids = order(groups);
    const i = ids.indexOf(id);
    focusNext.current = ids[i + 1] ?? ids[i - 1] ?? null;
    setNotice("");
    setGroups((gs) =>
      gs
        .map((g) => ({ ...g, notifications: g.notifications.filter((n) => n.id !== id) }))
        .filter((g) => g.notifications.length > 0),
    );
    // Refused: it comes back where it was, and the host's words say why.
    call({ call: "notify_dismiss", args: { id } }).catch((e: unknown) => {
      setGroups(before);
      setNotice(message(e));
    });
  };
  const clearAll = () => {
    const before = groups;
    setNotice("");
    setGroups([]);
    // Clear all goes with what it cleared: the focus goes to the heading.
    titleRef.current?.focus();
    call({ call: "notify_clear_all" }).catch((e: unknown) => {
      setGroups(before);
      setNotice(message(e));
    });
  };

  return (
    <>
      <div
        class="catcher"
        aria-hidden="true"
        onPointerDown={(e) => {
          if (e.target === e.currentTarget) close();
        }}
      />
      <div class="panel" role="dialog" aria-labelledby="history-title" ref={panelRef}>
        <div class="panel-head">
          <h1 class="panel-title" id="history-title" tabIndex={-1} ref={titleRef}>
            Notifications
          </h1>
          {groups.length > 0 && (
            <button type="button" class="clear" onClick={clearAll}>
              Clear all
            </button>
          )}
        </div>
        {groups.length === 0 ? (
          <p class="muted">No notifications</p>
        ) : (
          groups.map((g, i) => (
            <section key={g.app} class="group" aria-labelledby={`group-${i}`}>
              <h2 class="group-title" id={`group-${i}`} dir="auto">
                {g.app}
              </h2>
              {g.notifications.map((n) => (
                <Notification key={n.id} n={n} onAction={act} onDismiss={dismiss} />
              ))}
            </section>
          ))
        )}
        <p class="notice" role="status">
          {notice}
        </p>
      </div>
    </>
  );
}

// Opens and closes with the host: see lib/motion.ts.
startMotion();
const root = document.getElementById("root");
if (root) {
  render(<History />, root);
}
