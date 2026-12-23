// Podcasts: the shows someone follows, their episodes, and what plays.
import { useEffect, useRef, useState } from "preact/hooks";
import type { AppCall } from "../../gen/apps/AppCall";
import type { PodcastsDownload } from "../../gen/apps/PodcastsDownload";
import type { PodcastsEvent } from "../../gen/apps/PodcastsEvent";
import type { PodcastsFollowed } from "../../gen/apps/PodcastsFollowed";
import type { PodcastsListReply } from "../../gen/apps/PodcastsListReply";
import type { PodcastsView } from "../../gen/apps/PodcastsView";
import type { PodcastsWhich } from "../../gen/apps/PodcastsWhich";
import { followContrast } from "../../lib/a11y";
import { appCall, onHostEvent } from "@plutos/app/appbridge";
import { registerVerb, type VerbResult } from "@plutos/app/pap/verbs";
import { type AppApi, startApp } from "@plutos/app";
import { done, failed, refused, startPap } from "@plutos/app/frame/pap";
import { fmtSize } from "../files/words";
import { Add } from "./Add";
import { Art } from "./Art";
import { Episodes } from "./Episodes";
import { Player } from "./Player";
import "./podcasts.css";
import { words } from "./words";

/** How long Undo is offered after a show is unfollowed. */
export const UNDO_MS = 10_000;
/** How long after the last letter it searches. */
const TYPED_MS = 200;

type Place = "add" | PodcastsWhich;

function restored(app: AppApi): Place {
  try {
    const s = JSON.parse(app.restored ?? "null") as { show?: unknown } | null;
    return typeof s?.show === "string" ? { show: s.show } : "new";
  } catch {
    return "new";
  }
}

function Podcasts({ app }: { app: AppApi }) {
  const [view, setView] = useState<PodcastsView | null>(null);
  const [place, setPlace] = useState<Place>(() => restored(app));
  const [search, setSearch] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [said, setSaid] = useState("");
  const [undo, setUndo] = useState<{ show: string; name: string } | null>(null);
  const undoTimer = useRef<number | undefined>(undefined);
  const typed = useRef<number | undefined>(undefined);
  const shows = useRef<PodcastsView["shows"]>([]);
  shows.current = view?.shows ?? [];

  const arrived = (v: PodcastsView) => {
    setView(v);
    // It stays there when the first show comes, to say what came of it.
    if (v.shows.length === 0) setPlace("add");
  };

  const load = () => {
    appCall({ call: "podcasts_state" }).then(
      (v) => {
        arrived(v as PodcastsView);
        setError(null);
      },
      (e: unknown) => setError(words(e)),
    );
  };
  useEffect(() => {
    load();
    const seen = () => {
      if (!document.hidden) load();
    };
    document.addEventListener("visibilitychange", seen);
    const stop = onHostEvent((e) => {
      const ev = e as PodcastsEvent | null;
      if (ev?.event === "podcasts") arrived(ev.data);
      if (ev?.event === "podcasts_download") {
        const { data } = ev;
        const same = (d: PodcastsDownload) => d.show === data.show && d.episode === data.episode;
        setView((v) => v && { ...v, downloads: v.downloads.map((d) => (same(d) ? data : d)) });
      }
    });
    return () => {
      document.removeEventListener("visibilitychange", seen);
      stop();
      window.clearTimeout(undoTimer.current);
      window.clearTimeout(typed.current);
    };
  }, []);

  const send = (call: AppCall) => {
    setError(null);
    appCall(call).catch((e: unknown) => setError(words(e)));
  };

  const go = (to: Place) => {
    setPlace(to);
    setError(null);
    setSaid("");
    if (typeof to === "string" || "show" in to) {
      window.clearTimeout(typed.current);
      setSearch("");
      app.saveState(JSON.stringify(typeof to === "string" ? {} : to));
    }
  };

  const find = (text: string) => {
    setSearch(text);
    window.clearTimeout(typed.current);
    typed.current = window.setTimeout(() => go(text.trim() === "" ? "new" : { search: text.trim() }), TYPED_MS);
  };

  /** Puts the keyboard on something that is drawn after this. */
  const land = (id: string) => requestAnimationFrame(() => document.getElementById(id)?.focus());

  const add = () => {
    go("add");
    land("address");
  };

  const followed = (r: PodcastsFollowed) => {
    go({ show: r.show });
    if (r.already) setSaid("You already follow this show.");
    land("main-title");
  };

  const late = (r: PodcastsFollowed | string) => {
    if (typeof r === "string") return setError(r);
    const name = shows.current.find((s) => s.id === r.show)?.name ?? "the show";
    setSaid(r.already ? `You already follow ${name}.` : `You now follow ${name}.`);
  };

  const unfollow = (show: string, name: string) => {
    setError(null);
    appCall({ call: "podcasts_unfollow", args: { show } }).then(
      () => {
        go(view && view.shows.length > 1 ? "new" : "add");
        setUndo({ show, name });
        window.clearTimeout(undoTimer.current);
        undoTimer.current = window.setTimeout(() => setUndo(null), UNDO_MS);
        land("main-title");
      },
      (e: unknown) => setError(words(e)),
    );
  };

  const putBack = () => {
    if (!undo) return;
    window.clearTimeout(undoTimer.current);
    setUndo(null);
    appCall({ call: "podcasts_restore", args: { show: undo.show } }).then(
      () => {
        go({ show: undo.show });
        land("main-title");
      },
      (e: unknown) => setError(words(e)),
    );
  };

  // The assistant

  const playLatest = async (name: string): Promise<VerbResult> => {
    const asked = name.trim().toLowerCase();
    const shows = (view?.shows ?? []).filter((s) => asked !== "" && s.name.toLowerCase().includes(asked));
    const show = shows.find((s) => s.name.toLowerCase() === asked) ?? shows[0];
    if (!show) return refused("You don't follow a show with that name.");
    if (shows.length > 1 && show.name.toLowerCase() !== asked) {
      return refused(`More than one show has that in its name: ${shows.map((s) => s.name).join(", ")}.`);
    }
    try {
      const list = (await appCall({ call: "podcasts_list", args: { which: { show: show.id }, many: 1 } })) as PodcastsListReply;
      const latest = list.episodes[0];
      if (!latest) return refused("That show has no episodes yet.");
      await appCall({ call: "podcasts_play", args: { show: show.id, episode: latest.id } });
      return done();
    } catch (e) {
      return failed(words(e));
    }
  };
  const verb = useRef(playLatest);
  verb.current = playLatest;
  useEffect(() => {
    startPap();
    return registerVerb(
      {
        id: "podcasts.play_latest",
        label: "Play a show's latest episode",
        params: [{ name: "show", kind: "string" }],
        risk: "change",
        undo: "none",
      },
      (p) => verb.current(p.show as string),
    );
  }, []);

  // The keyboard

  const onKey = (e: KeyboardEvent) => {
    const ctrl = e.ctrlKey && !e.altKey && !e.shiftKey;
    const player = view?.player;
    const on = e.target instanceof Element ? e.target.closest("button, input, select") : null;
    if (ctrl && e.key === "f") {
      document.getElementById("podcasts-search")?.focus();
    } else if (ctrl && e.key === "n") {
      add();
    } else if (ctrl && e.key === "z" && undo && !on?.matches("input")) {
      putBack();
    } else if (e.key === "Escape" && place === "add" && view && view.shows.length > 0) {
      go("new");
      land("main-title");
    } else if (e.key === " " && !on && player) {
      send({ call: player.play === "paused" ? "podcasts_resume" : "podcasts_pause" });
    } else {
      return;
    }
    e.preventDefault();
  };
  const keys = useRef(onKey);
  keys.current = onKey;
  useEffect(() => {
    const listen = (e: KeyboardEvent) => keys.current(e);
    window.addEventListener("keydown", listen);
    return () => window.removeEventListener("keydown", listen);
  }, []);

  const wrong =
    error === null ? null : (
      <p class="error" role="alert">
        {error}
      </p>
    );
  if (!view) {
    return (
      <main class="podcasts start">
        {wrong}
        {error === null ? null : (
          <button type="button" class="quiet" onClick={load}>
            Try again
          </button>
        )}
      </main>
    );
  }

  const known = (id: string) => view.shows.some((s) => s.id === id);
  const at: Place =
    view.shows.length === 0 ? "add" : typeof place === "object" && "show" in place && !known(place.show) ? "new" : place;
  const on = typeof at === "object" && "show" in at ? at.show : null;
  const { player } = view;

  return (
    <main class="podcasts">
      <nav class="rail" aria-label="Your shows">
        <div class="rail-head">
          <h1>Podcasts</h1>
          <button type="button" class="primary" data-pap-key="podcasts.add" onClick={add}>
            Add a show
          </button>
        </div>
        {view.shows.length === 0 ? null : (
          <>
            <input
              id="podcasts-search"
              class="field"
              type="search"
              aria-label="Search your shows and their episodes"
              placeholder="Search"
              autocomplete="off"
              maxLength={200}
              data-pap-key="podcasts.search"
              value={search}
              onInput={(e) => find(e.currentTarget.value)}
            />
            <ul class="list">
              <li>
                <button
                  type="button"
                  class="row"
                  aria-current={at === "new" ? "true" : undefined}
                  data-pap-key="podcasts.new"
                  onClick={() => go("new")}
                >
                  <span class="name">New episodes</span>
                  {view.new > 0 ? <span class="count">{view.new}</span> : null}
                </button>
              </li>
              <li>
                <button
                  type="button"
                  class="row"
                  aria-current={at === "downloads" ? "true" : undefined}
                  data-pap-key="podcasts.downloads"
                  onClick={() => go("downloads")}
                >
                  <span class="name">Downloads</span>
                  {view.space > 0 ? <span class="count">{fmtSize(view.space)}</span> : null}
                </button>
              </li>
              {view.shows.map((s) => (
                <li key={s.id}>
                  <button
                    type="button"
                    class="row"
                    aria-current={on === s.id ? "true" : undefined}
                    data-pap-key={`podcasts.show.${s.id}`}
                    onClick={() => go({ show: s.id })}
                  >
                    <Art show={s} name={s.name} />
                    <span class="name" dir="auto">
                      {s.name}
                    </span>
                    {s.new > 0 ? (
                      <span class="count">
                        {s.new}
                        <span class="sr"> new</span>
                      </span>
                    ) : null}
                  </button>
                </li>
              ))}
            </ul>
          </>
        )}
      </nav>
      <div class="pane">
        {wrong}
        <p class="said" role="status">
          {said}
        </p>
        {at === "add" ? (
          <Add any={view.shows.length > 0} onFollowed={followed} onLate={late} />
        ) : (
          <Episodes
            key={JSON.stringify(at)}
            which={at}
            view={view}
            send={send}
            onShow={(id) => go({ show: id })}
            onUnfollow={unfollow}
            onError={setError}
          />
        )}
        {undo ? (
          <div class="toast" role="status">
            <span dir="auto">You no longer follow {undo.name}.</span>
            <button type="button" class="quiet" data-pap-key="podcasts.undo" onClick={putBack}>
              Undo
            </button>
          </div>
        ) : null}
      </div>
      {player ? <Player player={player} show={view.shows.find((s) => s.id === player.show)} send={send} /> : null}
    </main>
  );
}

const contrast = followContrast();
onHostEvent((e) => {
  const event = e as { event?: unknown; data?: { high?: unknown } } | null;
  if (event?.event === "contrast") contrast(event.data?.high === true);
});
startApp((app) => <Podcasts app={app} />, { look: "light" });
