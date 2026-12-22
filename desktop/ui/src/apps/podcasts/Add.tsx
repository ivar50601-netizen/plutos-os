import { useLayoutEffect, useRef, useState } from "preact/hooks";
import type { AppCall } from "../../gen/apps/AppCall";
import type { PodcastsFollowed } from "../../gen/apps/PodcastsFollowed";
import type { PodcastsImported } from "../../gen/apps/PodcastsImported";
import { appCall } from "@plutos/app/appbridge";
import { imported, words } from "./words";

interface Props {
  /** There are shows to save a list of. */
  any: boolean;
  onFollowed(r: PodcastsFollowed): void;
  /** The answer came after the person had gone elsewhere: the show, or why there is none. */
  onLate(r: PodcastsFollowed | string): void;
}

export function Add({ any, onFollowed, onLate }: Props) {
  const [address, setAddress] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [said, setSaid] = useState("");
  const here = useRef(true);
  useLayoutEffect(
    () => () => {
      here.current = false;
    },
    [],
  );

  const follow = async (e: Event) => {
    e.preventDefault();
    if (busy || address.trim() === "") return;
    setBusy(true);
    setError(null);
    try {
      const r = (await appCall({ call: "podcasts_follow", args: { address } })) as PodcastsFollowed;
      (here.current ? onFollowed : onLate)(r);
    } catch (why) {
      if (here.current) setError(words(why));
      else onLate(`${address.trim()} wasn't added. ${words(why)}`);
    } finally {
      setBusy(false);
    }
  };

  const list = async (call: AppCall, say: (reply: unknown) => string) => {
    setSaid("");
    try {
      const reply = await appCall(call);
      // Nothing was chosen.
      if (reply !== null) setSaid(say(reply));
    } catch (why) {
      setSaid(words(why));
    }
  };

  return (
    <section class="main add" aria-labelledby="main-title">
      <h2 id="main-title" tabIndex={-1}>
        Add a show
      </h2>
      {any ? null : <p>Follow a show to see its new episodes here.</p>}
      <form onSubmit={(e) => void follow(e)}>
        <label for="address">Address of the show's feed</label>
        <p id="address-help" class="help">
          Look on the show's website for a link called RSS, copy its address, and paste it here.
        </p>
        <div class="line">
          <input
            id="address"
            class="field"
            type="text"
            inputMode="url"
            autocomplete="off"
            spellcheck={false}
            maxLength={2048}
            placeholder="https://"
            aria-describedby={error === null ? "address-help" : "address-help address-error"}
            aria-invalid={error !== null}
            data-pap-key="podcasts.address"
            value={address}
            onInput={(e) => setAddress(e.currentTarget.value)}
          />
          <button type="submit" class="primary" aria-disabled={busy} data-pap-key="podcasts.follow">
            {busy ? "Looking…" : "Follow"}
          </button>
        </div>
        {error === null ? null : (
          <p id="address-error" class="error" role="alert">
            {error}
          </p>
        )}
      </form>
      <h3>Lists of shows</h3>
      <p class="help">Other podcast apps can save the shows you follow as an OPML file. Open that file here to follow them all.</p>
      <div class="line">
        <button
          type="button"
          class="quiet"
          data-pap-key="podcasts.import"
          onClick={() => void list({ call: "podcasts_import" }, (r) => imported(r as PodcastsImported))}
        >
          Open a list…
        </button>
        {any ? (
          <button
            type="button"
            class="quiet"
            data-pap-key="podcasts.export"
            onClick={() => void list({ call: "podcasts_export" }, () => "Your list is saved.")}
          >
            Save my list…
          </button>
        ) : null}
      </div>
      <p class="said" role="status">
        {said}
      </p>
      <p class="help">Plutos gets episodes straight from each show's own server, and tells nobody else what you follow or hear.</p>
    </section>
  );
}
