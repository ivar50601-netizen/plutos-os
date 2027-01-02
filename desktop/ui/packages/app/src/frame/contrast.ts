import { onHostEvent } from "../appbridge";

/** High contrast (`data-hc` on <html>, hc.css) for an app's page, which is sent no `a11y` event:
 * when the system asks for it, or when the host says so with
 * `{"event":"contrast","data":{"high":true}}` (WebKitGTK's GTK 4 build never matches the query). The
 * host says it when the page is ready, and at each change. The page's text grows with WebKit's own
 * zoom, and app.css stops what moves. */
export function followContrast(): void {
  const more = window.matchMedia("(prefers-contrast: more)");
  let told = false;
  const set = () => document.documentElement.toggleAttribute("data-hc", told || more.matches);
  more.addEventListener("change", set);
  onHostEvent((e) => {
    const event = e as { event?: unknown; data?: { high?: unknown } } | null;
    if (event?.event !== "contrast") return;
    told = event.data?.high === true;
    set();
  });
  set();
}
