// Plutos Browser's tab strip (Task 45c). It shows the host's tabs
// (browser_state) and sends every change as a browser_tab call; the host's
// next browser_state shows the result. The keys are every browser's: Ctrl+T,
// Ctrl+W, Ctrl+Shift+T, Ctrl+Tab; on a focused tab the arrows move along the
// strip and Ctrl+Shift+arrow moves the tab.
// A ready-made web app's window (`webApp`) has no new tab: the strip shows only
// while the site has opened more than one page, and closing the only page
// closes the window.
import { useEffect, useRef } from "preact/hooks";
import type { TabOp } from "../../gen/apps/TabOp";
import type { TabView } from "../../gen/apps/TabView";
import { appCall } from "@plutos/app/appbridge";

/** What a tab is called: its title, else its site, else "New tab". */
export function tabLabel(t: Pick<TabView, "title" | "url">): string {
  if (t.title.trim()) return t.title.trim();
  try {
    if (t.url) return new URL(t.url).host || t.url;
  } catch {
    return t.url;
  }
  return "New tab";
}

export function tabOp(op: TabOp): void {
  appCall({ call: "browser_tab", args: { op } }).catch((e: unknown) =>
    console.log(`browser: browser_tab failed: ${e instanceof Error ? e.message : String(e)}`),
  );
}

export function Tabs({ tabs, front, webApp = false }: { tabs: TabView[]; front: number; webApp?: boolean }) {
  const strip = useRef<HTMLDivElement>(null);
  // The latest list for the window-wide keys.
  const now = useRef({ tabs, front });
  now.current = { tabs, front };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!e.ctrlKey || e.altKey || e.metaKey) return;
      const { tabs: list, front: f } = now.current;
      const key = e.key.toLowerCase();
      if (webApp && key === "t") return;
      if (webApp && key === "w" && !e.shiftKey && list.length < 2) {
        appCall({ call: "app_request_close" }).catch(() => undefined);
      } else if (key === "t" && e.shiftKey) tabOp({ op: "reopen" });
      else if (key === "t") tabOp({ op: "new" });
      else if (key === "w" && !e.shiftKey && f) tabOp({ op: "close", id: f });
      else if (e.key === "Tab" && list.length > 1) {
        const at = list.findIndex((t) => t.id === f);
        const next = list[(at + (e.shiftKey ? list.length - 1 : 1)) % list.length]!;
        tabOp({ op: "switch", id: next.id });
      } else return;
      e.preventDefault();
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [webApp]);

  const onStripKey = (e: KeyboardEvent) => {
    const el = (e.target as HTMLElement).closest<HTMLElement>("[data-tab]");
    if (!el) return;
    const id = Number(el.dataset.tab);
    const at = tabs.findIndex((t) => t.id === id);
    if (at < 0) return;
    const step = e.key === "ArrowRight" ? 1 : e.key === "ArrowLeft" ? -1 : 0;
    if (e.key === "Delete") {
      e.preventDefault();
      tabOp({ op: "close", id });
    } else if (step && e.ctrlKey && e.shiftKey) {
      e.preventDefault();
      e.stopPropagation();
      const to = at + step;
      if (to >= 0 && to < tabs.length) tabOp({ op: "move", id, to });
    } else if (step && !e.ctrlKey) {
      e.preventDefault();
      const next = tabs[(at + step + tabs.length) % tabs.length]!;
      strip.current?.querySelector<HTMLElement>(`[data-tab="${next.id}"]`)?.focus();
    }
  };

  if (webApp && tabs.length < 2) return null;
  return (
    <div class="browser-strip">
      <div class="browser-tabs" role="tablist" aria-label="Tabs" ref={strip} onKeyDown={onStripKey}>
        {tabs.map((t, i) => {
          const label = tabLabel(t);
          // A tab on a site the person didn't allow is a tab with no name to
          // the assistant (Task 45h): its title and hover text are left out.
          const hidden = t.readable ? {} : { "data-pap-no-title": "" };
          const omit = t.readable ? {} : { "data-pap-omit": "" };
          return (
            <button
              type="button"
              role="tab"
              key={t.id}
              class="browser-tab"
              data-tab={t.id}
              {...hidden}
              data-pap-key={`browser.tab.${i}`}
              aria-selected={t.id === front}
              aria-busy={t.loading}
              aria-keyshortcuts="Delete Control+W"
              tabIndex={t.id === front ? 0 : -1}
              title={label}
              onClick={() => {
                if (t.id !== front) tabOp({ op: "switch", id: t.id });
              }}
              onAuxClick={(e) => {
                if (e.button === 1) tabOp({ op: "close", id: t.id });
              }}
            >
              <span class="browser-tab-label" {...omit}>
                {label}
              </span>
              {/* The keyboard closes a tab with Delete or Ctrl+W, so this
                  mark is for the pointer only. */}
              <span
                class="browser-tab-close"
                aria-hidden="true"
                title={`Close ${label}`}
                onClick={(e) => {
                  e.stopPropagation();
                  tabOp({ op: "close", id: t.id });
                }}
              >
                <svg width="10" height="10" viewBox="0 0 10 10">
                  <path d="M1 1l8 8M9 1l-8 8" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" />
                </svg>
              </span>
            </button>
          );
        })}
      </div>
      {webApp ? null : (
        <button
          type="button"
          class="browser-tab-new"
          aria-label="New tab"
          data-pap-key="browser.new_tab"
          aria-keyshortcuts="Control+T"
          title="New tab"
          onClick={() => tabOp({ op: "new" })}
        >
          <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
            <path d="M12 5v14M5 12h14" />
          </svg>
        </button>
      )}
    </div>
  );
}
