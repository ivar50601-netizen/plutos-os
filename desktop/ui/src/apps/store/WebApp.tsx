// Websites. "Ready-made apps" are the well-known websites Plutos has an app
// for: remove one from the launcher, or add it back. Each row says whose
// website it is, and the section that Plutos didn't make them.
// "Add a website as an app" is for any other. The address is the one thing a person
// types here; the host checks it (https only, a real site name, no password in
// it) and answers in plain words. Adding or removing writes or deletes only a
// launcher Pikko made, so it needs no approval.
import { useState } from "preact/hooks";
import type { AppCall } from "../../gen/apps/AppCall";
import { appCall } from "@plutos/app/appbridge";
import { AppIcon, appIconKey } from "@plutos/app/components/AppIcon";
import { Button } from "@plutos/app/components/Button";
import type { ReadyAppView, WebAppView, WebReply } from "./types";

interface Props {
  apps: WebAppView[] | null;
  ready: ReadyAppView[];
  onChange(lists: WebReply): void;
}

export function WebApps({ apps, ready, onChange }: Props) {
  const [name, setName] = useState("");
  const [site, setSite] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

  /** Adds or removes, and shows the lists as they then are. */
  const change = async (call: AppCall): Promise<boolean> => {
    if (busy) return false;
    setBusy(true);
    setError(null);
    try {
      onChange((await appCall(call)) as WebReply);
      return true;
    } catch (err) {
      setError(words(err));
      return false;
    } finally {
      setBusy(false);
    }
  };

  const add = async (e: Event) => {
    e.preventDefault();
    if (await change({ call: "store_web_app_add", args: { name: name.trim(), site: site.trim() } })) {
      setName("");
      setSite("");
    }
  };

  const remove = (id: string) => change({ call: "store_web_app_remove", args: { id } });

  return (
    <section class="websites" aria-label="Websites">
      <h1 tabIndex={-1}>Websites</h1>
      {ready.length > 0 ? (
        <>
          <h2>Ready-made apps</h2>
          <p class="web-note">
            These websites open from Apps in a window of their own. Plutos didn't make them, and isn't a partner of the companies that run them.
          </p>
          <ul class="rows" aria-label="Ready-made apps">
            {ready.map((a) => (
              <li key={a.id} class="row">
                <span class="row-main static">
                  <AppIcon class="web-icon" name={a.name} icon={appIconKey(a.id)} />
                  <span class="row-text">
                    <span class="row-name">{a.name}</span>
                    <span class="row-sum">
                      {a.shown_site}, run by {a.owner}
                    </span>
                  </span>
                </span>
                {a.here ? (
                  <Button busy={busy} aria-label={`Remove ${a.name}`} onClick={() => void remove(a.id)}>
                    Remove
                  </Button>
                ) : (
                  <Button
                    busy={busy}
                    aria-label={`Add ${a.name}`}
                    onClick={() => void change({ call: "store_web_app_add", args: { name: a.name, site: a.site } })}
                  >
                    Add
                  </Button>
                )}
              </li>
            ))}
          </ul>
        </>
      ) : null}
      <h2>Add a website as an app</h2>
      <form class="webform" onSubmit={(e) => void add(e)}>
        <label for="web-name">Name</label>
        <input
          id="web-name"
          type="text"
          maxLength={40}
          autocomplete="off"
          value={name}
          onInput={(e) => setName((e.currentTarget as HTMLInputElement).value)}
        />
        <label for="web-site">Website</label>
        <input
          id="web-site"
          type="text"
          inputMode="url"
          maxLength={2000}
          placeholder="https://example.com"
          autocomplete="off"
          value={site}
          onInput={(e) => setSite((e.currentTarget as HTMLInputElement).value)}
        />
        <button type="submit" class="btn go" aria-disabled={busy ? "true" : undefined}>
          Add website
        </button>
      </form>
      {error !== null ? (
        <p class="error" role="alert">
          {error}
        </p>
      ) : null}
      {apps === null ? null : apps.length === 0 ? (
        <p class="empty">No websites added yet.</p>
      ) : (
        <ul class="rows" aria-label="Websites you added">
          {apps.map((a) => (
            <li key={a.id} class="row">
              <span class="row-main static">
                <span class="row-text">
                  <span class="row-name">{a.name}</span>
                  <span class="row-sum">{a.site}</span>
                </span>
              </span>
              <Button busy={busy} aria-label={`Remove ${a.name}`} onClick={() => void remove(a.id)}>
                Remove
              </Button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
