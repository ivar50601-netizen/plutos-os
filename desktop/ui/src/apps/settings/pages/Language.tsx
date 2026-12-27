// Language & region: the language (shown by each language's own name, and
// marked with that language, so தமிழ் and हिन्दी read as themselves), the region that decides how dates,
// numbers and money are written (with a live preview), the keyboard layouts in
// order, and typing by sound (fcitx5): Chinese, Japanese, Korean, the Indic languages and Arabic.
//
// Every list comes from the host: a language, layout or input method is named
// by its id from the last reply. Nothing is installed from here: without the
// input-method add-on the section only says so. Names from the system are
// drawn as text only.
import { useCallback, useEffect, useRef, useState } from "preact/hooks";
import type { ImChoice } from "../../../gen/apps/ImChoice";
import type { LangInfoReply } from "../../../gen/apps/LangInfoReply";
import type { LangSource } from "../../../gen/apps/LangSource";
import { appCall } from "@plutos/app/appbridge";
import "./language.css";

const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

export const NEEDS_ADD_ON = "Typing in another language by sound needs the input-method add-on. Ask Plutos to add it.";
export const LANGUAGE_NOTE = "Takes effect when you sign in again.";

/** The language tag of a locale code, for `lang`: `ta_IN.UTF-8` is "ta-IN"
 * and `sr_RS@latin` is "sr-RS". `C.UTF-8` and `POSIX` name no language, so
 * they have none. */
export function langTag(code: string): string | undefined {
  const m = /^([a-z]{2,3})(?:_([A-Z]{2}|[0-9]{3}))?(?=[.@]|$)/.exec(code);
  if (!m) return undefined;
  return m[2] ? `${m[1]}-${m[2]}` : m[1];
}

/** The layouts with the one at `i` moved by `by` places (never off either end). */
export function moved(list: LangSource[], i: number, by: -1 | 1): LangSource[] {
  const j = i + by;
  if (j < 0 || j >= list.length) return list;
  const a = list[i];
  const b = list[j];
  if (!a || !b) return list;
  const next = list.slice();
  next[i] = b;
  next[j] = a;
  return next;
}

export function Language() {
  const [info, setInfo] = useState<LangInfoReply | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [adding, setAdding] = useState("");
  const [saved, setSaved] = useState(false);
  // Bumped by every change the person makes: an answer to an older ask is old.
  const changes = useRef(0);

  const refresh = useCallback(() => {
    const seen = changes.current;
    appCall({ call: "lang_info" }).then(
      (r) => {
        if (seen === changes.current) setInfo(r as LangInfoReply);
      },
      (e) => setError(words(e)),
    );
  }, []);
  useEffect(refresh, [refresh]);

  // The host's answer is the page as saved; a refusal is shown in words and
  // the page is asked for again, because a write can be saved yet not applied.
  const run = (call: Parameters<typeof appCall>[0], then?: () => void) => {
    setError(null);
    setSaved(false);
    changes.current += 1;
    appCall(call).then(
      (r) => {
        setInfo(r as LangInfoReply);
        then?.();
      },
      (e) => {
        setError(words(e));
        refresh();
      },
    );
  };

  const setLayouts = (sources: LangSource[]) => run({ call: "lang_set_layouts", args: { sources } });

  const toggleIm = (im: ImChoice, on: boolean) => {
    const ids = (info?.ims ?? []).filter((x) => (x.id === im.id ? on : x.on)).map((x) => x.id);
    run({ call: "lang_set_ims", args: { ids } });
  };

  const labelOf = (id: string) => info?.available_layouts.find((l) => l.id === id)?.label ?? id;
  const layouts = info?.layouts ?? [];
  const addable = (info?.available_layouts ?? []).filter((l) => !layouts.some((s) => s.id === l.id));

  return (
    <main class="lang" aria-label="Language & region">
      {error ? (
        <p class="lang-error" role="alert">
          {error}
        </p>
      ) : null}

      <section aria-labelledby="lang-language-h">
        <h2 id="lang-language-h">Language</h2>
        <div class="lang-row">
          <label class="lang-name" for="lang-language">
            Language
          </label>
          <select
            id="lang-language"
            value={info?.language ?? ""}
            disabled={info === null || info.languages.length === 0}
            onChange={(e) => {
              run({ call: "lang_set_language", args: { locale: (e.target as HTMLSelectElement).value } }, () =>
                setSaved(true),
              );
            }}
          >
            {(info?.languages ?? []).map((l) => (
              <option key={l.code} value={l.code} lang={langTag(l.code)}>
                {l.endonym}
              </option>
            ))}
          </select>
        </div>
        <p class="lang-note" role="status">
          {saved ? `Saved. ${LANGUAGE_NOTE}` : LANGUAGE_NOTE}
        </p>
      </section>

      <section aria-labelledby="lang-region-h">
        <h2 id="lang-region-h">Region and formats</h2>
        <div class="lang-row">
          <label class="lang-name" for="lang-region">
            Region
          </label>
          <select
            id="lang-region"
            value={info?.region ?? ""}
            disabled={info === null || info.regions.length === 0}
            onChange={(e) =>
              run({ call: "lang_set_region", args: { locale: (e.target as HTMLSelectElement).value } })
            }
          >
            {(info?.regions ?? []).map((l) => (
              <option key={l.code} value={l.code} lang={langTag(l.code)}>
                {l.endonym}
              </option>
            ))}
          </select>
        </div>
        {info ? (
          <dl class="lang-preview" aria-label="How this region writes things">
            <dt>Numbers</dt>
            <dd>{info.formats_preview.number}</dd>
            <dt>Money</dt>
            <dd>{info.formats_preview.money}</dd>
            <dt>Date</dt>
            <dd>{info.formats_preview.date}</dd>
            <dt>Time</dt>
            <dd>{info.formats_preview.time}</dd>
          </dl>
        ) : null}
      </section>

      <section aria-labelledby="lang-layouts-h">
        <h2 id="lang-layouts-h">Keyboard layouts</h2>
        {layouts.length > 1 ? (
          <p class="lang-note">
            Press Alt+Shift to switch between your layouts, or use the layout name in the menu bar. A change here
            applies at once; if the desktop can't take it live, it applies the next time you sign in.
          </p>
        ) : null}
        <ol class="lang-list">
          {layouts.map((s, i) => (
            <li key={s.id} class="lang-row">
              <span class="lang-name">{labelOf(s.id)}</span>
              <button
                type="button"
                class="lang-small"
                aria-label={`Move ${labelOf(s.id)} up`}
                disabled={i === 0}
                onClick={() => setLayouts(moved(layouts, i, -1))}
              >
                Up
              </button>
              <button
                type="button"
                class="lang-small"
                aria-label={`Move ${labelOf(s.id)} down`}
                disabled={i === layouts.length - 1}
                onClick={() => setLayouts(moved(layouts, i, 1))}
              >
                Down
              </button>
              <button
                type="button"
                class="lang-small"
                aria-label={`Remove ${labelOf(s.id)}`}
                disabled={layouts.length <= 1}
                onClick={() => setLayouts(layouts.filter((_, k) => k !== i))}
              >
                Remove
              </button>
            </li>
          ))}
        </ol>
        <div class="lang-row">
          <label class="lang-name" for="lang-add">
            Add a layout
          </label>
          <select id="lang-add" value={adding} disabled={addable.length === 0} onChange={(e) => setAdding((e.target as HTMLSelectElement).value)}>
            <option value="">Choose…</option>
            {addable.map((l) => (
              <option key={l.id} value={l.id}>
                {l.label}
              </option>
            ))}
          </select>
          <button
            type="button"
            class="lang-small"
            disabled={!adding}
            onClick={() => {
              const id = adding;
              setAdding("");
              setLayouts([...layouts, { kind: "xkb", id }]);
            }}
          >
            Add
          </button>
        </div>
      </section>

      <section aria-labelledby="lang-ime-h">
        <h2 id="lang-ime-h">Typing by sound</h2>
        {info && !info.fcitx5_installed ? (
          <p class="lang-note">{NEEDS_ADD_ON}</p>
        ) : (
          <ul class="lang-list">
            {(info?.ims ?? []).map((im) => (
              <li key={im.id} class="lang-row">
                <label class="lang-name" for={`lang-im-${im.id}`}>
                  {im.label}
                </label>
                <input
                  id={`lang-im-${im.id}`}
                  type="checkbox"
                  role="switch"
                  data-pap-key={`settings.language.input_method.${im.id}`}
                  checked={im.on}
                  onChange={(e) => toggleIm(im, (e.target as HTMLInputElement).checked)}
                />
              </li>
            ))}
          </ul>
        )}
      </section>
    </main>
  );
}
