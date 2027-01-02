// The popover (Task 45d): a small chrome page laid over the page area, in the chrome's own
// context. The browser menu, the downloads list, the bookmarks and the About page open here, so nothing is ever
// drawn into a web page and a page can neither see nor click a menu. The host says what to show
// (`tools.popover`); Escape closes it.
import { useEffect, useState } from "preact/hooks";
import type { BrowserState } from "../../../gen/apps/BrowserState";
import { appCall, onHostEvent } from "@plutos/app/appbridge";
import { startApp } from "@plutos/app";
import { About } from "../About";
import { Bookmarks } from "../Bookmarks";
import { Downloads } from "../Downloads";
import { Menu, menu } from "../Menu";
import "../browser.css";
import "../tools.css";

function Popover() {
  const [state, setState] = useState<BrowserState | null>(null);

  useEffect(() => {
    const off = onHostEvent((e) => {
      const ev = e as { event?: string; data?: BrowserState };
      if (ev.event === "browser_state" && ev.data) setState(ev.data);
    });
    appCall({ call: "browser_ready" }).then(
      (s) => setState((now) => now ?? (s as BrowserState)),
      () => undefined,
    );
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        menu("close");
      }
    };
    // The view is taller than a short card: a press under the card is a press
    // beside it.
    const onPress = (e: PointerEvent) => {
      if (e.target instanceof Element && !e.target.closest(".bt-pop")) menu("close");
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("pointerdown", onPress);
    return () => {
      off();
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("pointerdown", onPress);
    };
  }, []);

  const tools = state?.tools;
  if (!tools?.popover) return null;
  return (
    <div class={state?.private ? "bt-pop browser-private" : "bt-pop"}>
      {tools.popover !== "menu" ? (
        <button type="button" class="bt-back" onClick={() => menu("show")}>
          ‹ Menu
        </button>
      ) : null}
      {tools.popover === "menu" ? <Menu tools={tools} webApp={state?.web_app?.name} /> : null}
      {tools.popover === "downloads" ? <Downloads items={tools.downloads} /> : null}
      {tools.popover === "bookmarks" ? <Bookmarks items={tools.bookmarks} /> : null}
      {tools.popover === "about" ? <About webApp={state?.web_app} /> : null}
    </div>
  );
}

startApp(() => <Popover />, { look: "light" });
