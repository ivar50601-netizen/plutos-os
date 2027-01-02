// AI & privacy: where the assistant runs, its key and spending limit, how it
// talks, what it may do on its own, the folders it may send to the cloud, what
// it never looks at, what it may see and use in each app, and what is using
// the camera and microphone now.
//
// The page asks the host for everything in one `ai_overview` and lists it
// again when the host says agentd changed something (`ai` events). The key is
// typed in the host's own window, never here: the row only says whether one is
// saved. Rows the assistant cannot do yet are not shown; the on-device model
// says so in words while it is not there.
//
// "Apps Plutos can see and use" (the Plutos Agent Protocol's rights per app)
// lists each app with five switches. The host reads the saved list; a change
// goes to the shell, which saves it (Settings never writes that file). An
// app on the never-show list is greyed, with every switch off and locked.
import { useCallback, useEffect, useRef, useState } from "preact/hooks";
import type { AiNotesCloud } from "../../../gen/apps/AiNotesCloud";
import type { AiNeverShowReply } from "../../../gen/apps/AiNeverShowReply";
import type { AiOverviewReply } from "../../../gen/apps/AiOverviewReply";
import type { AiPapApp } from "../../../gen/apps/AiPapApp";
import type { AiPapReply } from "../../../gen/apps/AiPapReply";
import type { AiPapSite } from "../../../gen/apps/AiPapSite";
import type { AiPapSwitches } from "../../../gen/apps/AiPapSwitches";
import type { AiPrefChoice } from "../../../gen/apps/AiPrefChoice";
import type { AiPrivacyReply } from "../../../gen/apps/AiPrivacyReply";
import type { AiRepeatsReply } from "../../../gen/apps/AiRepeatsReply";
import type { AiTierChoice } from "../../../gen/apps/AiTierChoice";
import { appCall, onHostEvent } from "@plutos/app/appbridge";
import { usePref } from "../../../lib/prefs";
import { PhoneControl } from "./Phone";
import "./ai.css";
import "./phone.css";

const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

const POLL_MS = 5000;

/** The three things a person may choose. There is no "always allow". */
export const TIER_CHOICES: { value: AiTierChoice; label: string }[] = [
  { value: "just_does_it", label: "Just does it" },
  { value: "asks_first", label: "Asks me first" },
  { value: "off", label: "Off" },
];

export const SPEND_CAPS = [5, 10, 20, 50, 100, 250, 500, 1000];

export const ON_DEVICE_LINE = "On-device model: arrives in an update";
export const WINDOW_SORT_NOTE =
  "Group my windows by app works now; sorting by what's in them needs the on-device model.";

/** "write_files" -> "Write files". */
export function actionLabel(action: string): string {
  const spaced = action.replace(/[_-]+/g, " ").trim();
  return spaced.charAt(0).toUpperCase() + spaced.slice(1);
}

/** Whole cents as dollars: 1234 -> "$12.34". */
export function dollars(cents: number): string {
  return `$${(cents / 100).toFixed(2)}`;
}

export function spendLine(monthCents: number, capUsd: number): string {
  return `${dollars(monthCents)} of $${capUsd} this month`;
}

function inUse(label: string, names: string[]): string {
  return names.length === 0 ? `${label}: not in use` : `${label}: in use by ${names.join(", ")}`;
}

function when(unix: number): string {
  return new Date(unix * 1000).toLocaleString();
}

/** The five switches of each app, in order. "Use" still asks first for
 * anything risky, by tier. */
export const PAP_SWITCHES: { key: keyof AiPapSwitches; label: string; note?: string }[] = [
  { key: "see", label: "See" },
  { key: "see_text", label: "Read text" },
  { key: "act", label: "Use", note: "Asks first for risky steps" },
  { key: "pixels", label: "Pixels" },
  { key: "teach", label: "Teach" },
];

/** A host that has no such list (an older one) answers null: no section. */
function isPap(r: unknown): r is AiPapReply {
  return typeof r === "object" && r !== null && Array.isArray((r as AiPapReply).apps);
}

/** A site's key part for the assistant: the whole site, scheme and port
 * kept (http and https apart), anything but letters, digits, dots and dashes
 * as "_". */
function siteKey(site: AiPapSite): string {
  return `site.${site.site.replace(/[^\p{L}\p{N}.-]/gu, "_")}`;
}

/** A site's row as an app's (Task 44a): changed the same way, the site for
 * the id. */
function siteRow(site: AiPapSite): AiPapApp {
  return { id: site.site, name: site.name, rights: site.rights, never_shown: site.never_shown, asks_first: false };
}

/** One row: its name, then the five switches. `keyId` names them for the
 * assistant (the page stays see-only to it). */
function PapRow({
  row,
  keyId,
  noteId,
  locked,
  onFlip,
}: {
  row: AiPapApp;
  keyId: string;
  noteId: string;
  locked: boolean;
  onFlip(app: AiPapApp, key: keyof AiPapSwitches, on: boolean): void;
}) {
  return (
    <div role="group" aria-label={row.name}>
      <p class="ai-pap-name">
        <span dir="auto">{row.name}</span>
        {row.never_shown ? (
          <span class="ai-note-inline">Never shown</span>
        ) : row.asks_first ? (
          <span class="ai-note-inline">Asks the first time</span>
        ) : null}
      </p>
      <div class="ai-pap-switches">
        {PAP_SWITCHES.map((sw) => {
          const note = sw.note ? `${noteId}-${sw.key}-note` : undefined;
          return (
            <div class="ai-pap-switch" key={sw.key}>
              <label>
                <input
                  type="checkbox"
                  role="switch"
                  data-pap-key={`settings.ai.pap.${keyId}.${sw.key}`}
                  checked={row.rights[sw.key]}
                  disabled={locked}
                  aria-describedby={note}
                  onChange={(e) => onFlip(row, sw.key, (e.target as HTMLInputElement).checked)}
                />
                {sw.label}
              </label>
              {sw.note ? (
                <span class="ai-note-inline" id={note}>
                  {sw.note}
                </span>
              ) : null}
            </div>
          );
        })}
      </div>
    </div>
  );
}

/** A browser's sites (Task 44a), under it: each with its own five switches.
 * A page never gets more than its browser. */
function PapSites({
  label,
  sites,
  locked,
  onFlip,
}: {
  label: string;
  sites: AiPapSite[];
  locked: (row: AiPapApp) => boolean;
  onFlip(app: AiPapApp, key: keyof AiPapSwitches, on: boolean): void;
}) {
  return (
    <ul class="ai-pap ai-pap-sites" aria-label={label}>
      {sites.map((site, i) => {
        const row = siteRow(site);
        return (
          <li
            key={site.site}
            class={site.never_shown ? "ai-pap-app ai-pap-site never" : "ai-pap-app ai-pap-site"}
            data-pap-omit={site.never_shown ? "" : undefined}
          >
            <PapRow row={row} keyId={siteKey(site)} noteId={`ai-pap-site-${i}`} locked={locked(row)} onFlip={onFlip} />
          </li>
        );
      })}
    </ul>
  );
}

/** "Apps Plutos can see and use": one row per app, five switches each, and
 * under each browser the sites saved for it (Task 44a). */
function PapApps({
  reply,
  busy,
  onFlip,
}: {
  reply: AiPapReply;
  /** The app (or site) whose change is on its way: its row waits for the
   * answer. */
  busy: string | null;
  onFlip(app: AiPapApp, key: keyof AiPapSwitches, on: boolean): void;
}) {
  const sites = reply.sites ?? [];
  const appIds = new Set(reply.apps.map((a) => a.id));
  const under = (id: string) => sites.filter((s) => s.browser === id);
  const elsewhere = sites.filter((s) => s.browser === null || !appIds.has(s.browser));
  const locked = (row: AiPapApp) => row.never_shown || reply.damaged !== null || busy === row.id;
  return (
    <section aria-labelledby="ai-pap-h">
      <h2 id="ai-pap-h">Apps Plutos can see and use</h2>
      {reply.damaged !== null ? (
        <p class="ai-error" role="alert">
          {reply.damaged}
        </p>
      ) : null}
      {reply.apps.length === 0 ? <p class="ai-note">No apps yet.</p> : null}
      <ul class="ai-pap" aria-label="Apps">
        {reply.apps.map((app, i) => {
          const theirs = under(app.id);
          return (
            <li
              key={app.id}
              class={app.never_shown ? "ai-pap-app never" : "ai-pap-app"}
              // A never-show app is never named to the assistant.
              data-pap-omit={app.never_shown ? "" : undefined}
            >
              <PapRow row={app} keyId={app.id} noteId={`ai-pap-${i}`} locked={locked(app)} onFlip={onFlip} />
              {theirs.length > 0 ? (
                <PapSites label={`Sites in ${app.name}`} sites={theirs} locked={locked} onFlip={onFlip} />
              ) : null}
            </li>
          );
        })}
      </ul>
      {elsewhere.length > 0 ? (
        <>
          <h3 class="ai-pap-sites-h">Sites</h3>
          <PapSites label="Sites" sites={elsewhere} locked={locked} onFlip={onFlip} />
        </>
      ) : null}
    </section>
  );
}

/** "4 days" or "1 day". */
export function daysWords(n: number): string {
  return n === 1 ? "1 day" : `${n} days`;
}

/** "Suggest small apps for jobs I repeat": the switch (off until turned on),
 * what was noticed, the jobs that fill an app, and Clear. All of it is kept
 * on this computer by the assistant. */
function Repeats({ onError }: { onError: (e: string | null) => void }) {
  const [rep, setRep] = useState<AiRepeatsReply | null>(null);
  const [open, setOpen] = useState(false);
  const live = useRef(true);
  const send = useCallback(
    (c: Parameters<typeof appCall>[0]) => {
      onError(null);
      appCall(c).then(
        (r) => live.current && setRep(r as AiRepeatsReply),
        (e) => live.current && onError(words(e)),
      );
    },
    [onError],
  );
  useEffect(() => {
    live.current = true;
    // An older assistant doesn't know the row: it stays hidden.
    appCall({ call: "ai_repeats" }).then(
      (r) => live.current && setRep(r as AiRepeatsReply),
      () => {},
    );
    return () => {
      live.current = false;
    };
  }, []);
  if (!rep) return null;
  return (
    <>
      <div class="ai-row">
        <label class="ai-name" for="ai-repeats">
          Suggest small apps for jobs I repeat
          <span class="ai-note-inline">Noticed on this computer only</span>
        </label>
        <input
          id="ai-repeats"
          type="checkbox"
          role="switch"
          data-pap-key="settings.ai.repeats"
          checked={rep.on}
          onChange={(e) => send({ call: "ai_repeats_set", args: { on: (e.target as HTMLInputElement).checked } })}
        />
      </div>
      {rep.note ? <p class="ai-note">{rep.note}</p> : null}
      <div class="ai-row">
        <button type="button" class="ai-small" aria-expanded={open} onClick={() => setOpen(!open)}>
          {open ? "Hide what was noticed" : "See what was noticed"}
        </button>
        <button type="button" class="ai-small" onClick={() => send({ call: "ai_repeats_clear" })}>
          Clear
        </button>
      </div>
      {open ? (
        <ul class="ai-log" aria-label="What was noticed">
          {rep.noticed.length === 0 && rep.feeds.length === 0 ? <li class="ai-note">Nothing yet.</li> : null}
          {rep.noticed.map((n) => (
            <li key={`n-${n.name}`} dir="auto">
              {`Ran \u201c${n.name}\u201d, ${daysWords(n.days)} in the last 4 weeks`}
            </li>
          ))}
          {rep.feeds.map((f) => (
            <li key={`f-${f.name}-${f.app}`} dir="auto">
              {`\u201c${f.name}\u201d puts its results into your app ${f.app}`}
            </li>
          ))}
        </ul>
      ) : null}
    </>
  );
}

export function Ai() {
  const [ov, setOv] = useState<AiOverviewReply | null>(null);
  const [privacy, setPrivacy] = useState<AiPrivacyReply | null>(null);
  const [never, setNever] = useState<AiNeverShowReply | null>(null);
  const [pap, setPap] = useState<AiPapReply | null>(null);
  const [papBusy, setPapBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [name, setName] = useState<string | null>(null);
  const [model, setModel] = useState<string | null>(null);
  const [adding, setAdding] = useState("");
  const [keyBusy, setKeyBusy] = useState(false);
  const live = useRef(true);
  const screen = usePref<boolean>("screen_access");

  const load = useCallback(() => {
    appCall({ call: "ai_overview" }).then(
      (r) => {
        if (live.current) setOv(r as AiOverviewReply);
      },
      (e) => live.current && setError(words(e)),
    );
  }, []);

  const loadPrivacy = useCallback(() => {
    appCall({ call: "ai_privacy_dashboard" }).then(
      (r) => {
        if (live.current) setPrivacy(r as AiPrivacyReply);
      },
      () => {},
    );
  }, []);

  const loadPap = useCallback(() => {
    appCall({ call: "ai_pap_rights" }).then(
      (r) => {
        if (live.current) setPap(isPap(r) ? r : null);
      },
      () => {},
    );
  }, []);

  useEffect(() => {
    live.current = true;
    load();
    loadPrivacy();
    loadPap();
    appCall({ call: "ai_never_show_list" }).then(
      (r) => live.current && setNever(r as AiNeverShowReply),
      (e) => live.current && setError(words(e)),
    );
    const stop = onHostEvent((e) => {
      if (typeof e === "object" && e !== null && (e as { event?: unknown }).event === "ai") {
        load();
        loadPrivacy();
      }
    });
    const poll = window.setInterval(() => {
      if (document.visibilityState === "visible") loadPrivacy();
    }, POLL_MS);
    // The shell may have saved an answer ("Always") while away.
    const focus = () => {
      loadPrivacy();
      loadPap();
    };
    window.addEventListener("focus", focus);
    return () => {
      live.current = false;
      stop();
      window.clearInterval(poll);
      window.removeEventListener("focus", focus);
    };
  }, [load, loadPrivacy, loadPap]);

  /** One change: the host's words on a refusal, then the page is read again. */
  const act = (c: Parameters<typeof appCall>[0]): Promise<unknown> => {
    setError(null);
    return appCall(c).then(
      (r) => {
        load();
        return r;
      },
      (e) => {
        setError(words(e));
        load();
      },
    );
  };
  const setPref = (pref: AiPrefChoice) => void act({ call: "ai_set_pref", args: { pref } });

  const setKey = () => {
    setKeyBusy(true);
    void act({ call: "ai_set_key" }).finally(() => live.current && setKeyBusy(false));
  };

  const saveNever = (apps: string[]) => {
    setError(null);
    appCall({ call: "ai_never_show_set", args: { apps } }).then(
      (r) => {
        if (!live.current) return;
        setNever(r as AiNeverShowReply);
        loadPap();
      },
      (e) => live.current && setError(words(e)),
    );
  };

  /** One switch of one app: all five go to the host, which has the shell
   * save them; the reply is the list read again. */
  const flipPap = (app: AiPapApp, key: keyof AiPapSwitches, on: boolean) => {
    // One change at a time per app: a second flip before the answer would
    // send the rights as last drawn and undo the first.
    if (papBusy === app.id) return;
    setError(null);
    setPapBusy(app.id);
    appCall({ call: "ai_pap_set", args: { app_id: app.id, rights: { ...app.rights, [key]: on } } })
      .then(
        (r) => {
          if (live.current && isPap(r)) setPap(r);
        },
        (e) => {
          if (!live.current) return;
          setError(words(e));
          loadPap();
        },
      )
      .finally(() => {
        if (live.current) setPapBusy(null);
      });
  };

  if (!ov) {
    return (
      <main class="ai" aria-label="AI and privacy">
        {error ? (
          <p class="ai-error" role="alert">
            {error}
          </p>
        ) : (
          <p class="ai-note">Looking…</p>
        )}
      </main>
    );
  }

  const { status, prefs, spend, tiers } = ov;
  const editable = tiers.filter((t) => t.tier !== "user_only");
  const onlyYou = tiers.filter((t) => t.tier === "user_only");
  const capOptions = SPEND_CAPS.includes(spend.cap_usd) ? SPEND_CAPS : [...SPEND_CAPS, spend.cap_usd].sort((a, b) => a - b);
  const nameText = name ?? prefs.assistant_name;
  const modelText = model ?? prefs.cloud_model;

  return (
    <main class="ai" aria-label="AI and privacy">
      {error ? (
        <p class="ai-error" role="alert">
          {error}
        </p>
      ) : null}
      {status.safe_mode ? <p class="ai-note">{status.safe_mode}</p> : null}

      <section aria-labelledby="ai-where-h">
        <h2 id="ai-where-h">Where the AI runs</h2>
        <div class="ai-row">
          <label class="ai-name" for="ai-device-only">
            This device only
            <span class="ai-note-inline">Nothing is sent to the cloud</span>
          </label>
          <input
            id="ai-device-only"
            type="checkbox"
            role="switch"
            data-pap-key="settings.ai.device_only"
            checked={status.device_only}
            onChange={(e) =>
              void act({ call: "ai_set_device_only", args: { on: (e.target as HTMLInputElement).checked } })
            }
          />
        </div>
        {!status.local_model ? <p class="ai-note">{ON_DEVICE_LINE}</p> : null}
        <div class="ai-row">
          <span class="ai-name">Cloud key</span>
          <span class="ai-value">{status.cloud_configured ? "A key is saved" : "No key yet"}</span>
          <button type="button" class="ai-small" disabled={keyBusy} onClick={setKey}>
            {status.cloud_configured ? "Change key…" : "Add a key…"}
          </button>
        </div>
        <div class="ai-row">
          <label class="ai-name" for="ai-cap">
            Monthly spending limit
          </label>
          <select
            id="ai-cap"
            value={String(spend.cap_usd)}
            onChange={(e) => setPref({ spend_cap_usd: Number((e.target as HTMLSelectElement).value) })}
          >
            {capOptions.map((c) => (
              <option key={c} value={String(c)}>{`$${c}`}</option>
            ))}
          </select>
          <span class="ai-value" id="ai-spend">
            {spendLine(spend.month_cents, spend.cap_usd)}
          </span>
        </div>
        <div class="ai-row">
          <label class="ai-name" for="ai-model">
            Cloud model
          </label>
          <input
            id="ai-model"
            type="text"
            maxLength={100}
            value={modelText}
            onInput={(e) => setModel((e.target as HTMLInputElement).value)}
            onChange={(e) => {
              const v = (e.target as HTMLInputElement).value.trim();
              setModel(null);
              if (v !== "" && v !== prefs.cloud_model) setPref({ cloud_model: v });
            }}
          />
        </div>
      </section>

      <section aria-labelledby="ai-talk-h">
        <h2 id="ai-talk-h">How it talks</h2>
        <div class="ai-row">
          <label class="ai-name" for="ai-assistant-name">
            Its name
          </label>
          <input
            id="ai-assistant-name"
            type="text"
            maxLength={40}
            value={nameText}
            onInput={(e) => setName((e.target as HTMLInputElement).value)}
            onChange={(e) => {
              const v = (e.target as HTMLInputElement).value.trim();
              setName(null);
              if (v !== "" && v !== prefs.assistant_name) setPref({ assistant_name: v });
            }}
          />
        </div>
        <div class="ai-row">
          <label class="ai-name" for="ai-tone">
            Replies
          </label>
          <select
            id="ai-tone"
            value={prefs.tone}
            onChange={(e) => setPref({ tone: (e.target as HTMLSelectElement).value as "brief" | "chatty" })}
          >
            <option value="brief">Short</option>
            <option value="chatty">Chatty</option>
          </select>
        </div>
        <div class="ai-row">
          <label class="ai-name" for="ai-formality">
            Manner
          </label>
          <select
            id="ai-formality"
            value={prefs.formality}
            onChange={(e) =>
              setPref({ formality: (e.target as HTMLSelectElement).value as "friendly" | "formal" })
            }
          >
            <option value="friendly">Friendly</option>
            <option value="formal">Formal</option>
          </select>
        </div>
        <div class="ai-row">
          <label class="ai-name" for="ai-show-me-how">
            Show me how
            <span class="ai-note-inline">Explain what it did, step by step</span>
          </label>
          <input
            id="ai-show-me-how"
            type="checkbox"
            role="switch"
            data-pap-key="settings.ai.show_me_how"
            checked={prefs.show_me_how}
            onChange={(e) => setPref({ show_me_how: (e.target as HTMLInputElement).checked })}
          />
        </div>
        <div class="ai-row">
          <label class="ai-name" for="ai-notes-cloud">
            Notes in the cloud
            <span class="ai-note-inline">Whether Summarise may send a note to the cloud</span>
          </label>
          <select
            id="ai-notes-cloud"
            value={prefs.notes_cloud}
            onChange={(e) => setPref({ notes_cloud: (e.target as HTMLSelectElement).value as AiNotesCloud })}
          >
            <option value="ask">Ask me first</option>
            <option value="allow">Allowed</option>
            <option value="never">Never send</option>
          </select>
        </div>
        <div class="ai-row">
          <label class="ai-name" for="ai-window-sort">
            Sort my windows
          </label>
          <input
            id="ai-window-sort"
            type="checkbox"
            role="switch"
            data-pap-key="settings.ai.window_sort"
            checked={prefs.window_sort}
            onChange={(e) => setPref({ window_sort: (e.target as HTMLInputElement).checked })}
          />
        </div>
        {!status.local_model ? <p class="ai-note">{WINDOW_SORT_NOTE}</p> : null}
        <Repeats onError={setError} />
      </section>

      <section aria-labelledby="ai-tiers-h">
        <h2 id="ai-tiers-h">What it may do</h2>
        {editable.map((t, i) => (
          <div class="ai-row" key={t.action}>
            <label class="ai-name" for={`ai-tier-${i}`}>
              {actionLabel(t.action)}
            </label>
            <select
              id={`ai-tier-${i}`}
              value={t.tier}
              onChange={(e) =>
                void act({
                  call: "ai_set_tier",
                  args: { action: t.action, tier: (e.target as HTMLSelectElement).value as AiTierChoice },
                })
              }
            >
              {TIER_CHOICES.map((c) => (
                <option key={c.value} value={c.value}>
                  {c.label}
                </option>
              ))}
            </select>
          </div>
        ))}
        {onlyYou.length > 0 ? (
          <div role="group" aria-labelledby="ai-only-you-h" class="ai-only-you">
            <h3 id="ai-only-you-h">Only you</h3>
            <p class="ai-note">The assistant never does these. Only you can.</p>
            <ul>
              {onlyYou.map((t) => (
                <li key={t.action}>{actionLabel(t.action)}</li>
              ))}
            </ul>
          </div>
        ) : null}
      </section>

      <section aria-labelledby="ai-folders-h">
        <h2 id="ai-folders-h">Folders it may send to the cloud</h2>
        {prefs.cloud_folders.length === 0 ? <p class="ai-note">None. Nothing in your folders is sent.</p> : null}
        {prefs.cloud_folders.map((f, i) => (
          <div class="ai-row" key={f}>
            <span class="ai-name ai-path">{f}</span>
            <button
              type="button"
              class="ai-small"
              aria-label={`Remove ${f}`}
              onClick={() => void act({ call: "ai_remove_cloud_folder", args: { index: i } })}
            >
              Remove
            </button>
          </div>
        ))}
        <div class="ai-row">
          <button type="button" class="ai-small" onClick={() => void act({ call: "ai_add_cloud_folder" })}>
            Add a folder…
          </button>
        </div>
      </section>

      <section aria-labelledby="ai-privacy-h">
        <h2 id="ai-privacy-h">Privacy</h2>
        <div class="ai-row">
          <label class="ai-name" for="ai-screen-access">
            Let the assistant see my screen and use apps for me
            <span class="ai-note-inline">Off until you turn it on</span>
          </label>
          <input
            id="ai-screen-access"
            type="checkbox"
            role="switch"
            data-pap-key="settings.ai.screen_access"
            disabled={screen.value === undefined}
            checked={screen.value === true}
            onChange={(e) => void screen.set((e.target as HTMLInputElement).checked)}
          />
          {screen.error ? (
            <span class="ai-error" role="alert">
              {screen.error}
            </span>
          ) : null}
        </div>
        {privacy ? (
          <>
            <p class="ai-note" id="ai-camera">
              {inUse("Camera", privacy.camera_in_use)}
            </p>
            <p class="ai-note" id="ai-mic">
              {inUse("Microphone", privacy.mic_in_use)}
            </p>
            <h3>Recent cloud use</h3>
            {privacy.cloud_log.length === 0 ? (
              <p class="ai-note">Nothing has been sent to the cloud.</p>
            ) : (
              <ul class="ai-log">
                {privacy.cloud_log.map((l) => (
                  <li key={`${l.at_unix}-${l.model}`}>
                    {`${when(l.at_unix)}: ${l.model}, ${l.cost_cents === 0 ? "under $0.01" : dollars(l.cost_cents)}`}
                  </li>
                ))}
              </ul>
            )}
          </>
        ) : null}
      </section>

      <PhoneControl />

      {pap ? <PapApps reply={pap} busy={papBusy} onFlip={flipPap} /> : null}

      {never ? (
        <section aria-labelledby="ai-never-h">
          <h2 id="ai-never-h">Apps it never looks at</h2>
          <p class="ai-note">{`Always hidden: ${never.defaults.join(", ")}.`}</p>
          {never.mine.map((a) => (
            <div class="ai-row" key={a.id}>
              <span class="ai-name">{a.name}</span>
              <button
                type="button"
                class="ai-small"
                aria-label={`Stop hiding ${a.name}`}
                onClick={() => saveNever(never.mine.filter((m) => m.id !== a.id).map((m) => m.id))}
              >
                Remove
              </button>
            </div>
          ))}
          <div class="ai-row">
            <label class="ai-name" for="ai-never-add">
              Add an app
            </label>
            <select id="ai-never-add" value={adding} onChange={(e) => setAdding((e.target as HTMLSelectElement).value)}>
              <option value="">Choose an app</option>
              {never.installed
                .filter((a) => !never.mine.some((m) => m.id === a.id))
                .map((a) => (
                  <option key={a.id} value={a.id}>
                    {a.name}
                  </option>
                ))}
            </select>
            <button
              type="button"
              class="ai-small"
              disabled={adding === ""}
              onClick={() => {
                saveNever([...never.mine.map((m) => m.id), adding]);
                setAdding("");
              }}
            >
              Add
            </button>
          </div>
        </section>
      ) : null}
    </main>
  );
}
