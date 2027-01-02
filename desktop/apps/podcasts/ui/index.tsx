// Podcasts: the shows someone follows, New, downloads, and a slim player
// (SPEC-0032). A narrow list on the left, the chosen thing on the right, the
// player at the bottom while something plays.
//
// The page never goes online itself (connect-src 'none'): the backend fetches,
// over HTTPS only, and only when the person acts. Opening the app is one: the
// page asks `podcasts_check` once, then every 30 minutes while it is open; the
// backend checks only the shows that are due. Following, unfollowing and
// importing are see only (data-pap-see-only): the person does those.
import type { JSX } from "preact";
import { useCallback, useEffect, useRef, useState } from "preact/hooks";
import type { PodcastsCall } from "./gen/PodcastsCall";
import type { PodcastsChecked } from "./gen/PodcastsChecked";
import type { PodcastsEpisodeRow } from "./gen/PodcastsEpisodeRow";
import type { PodcastsHit } from "./gen/PodcastsHit";
import type { PodcastsNow } from "./gen/PodcastsNow";
import type { PodcastsShowView } from "./gen/PodcastsShowView";
import type { PodcastsView } from "./gen/PodcastsView";
import { call } from "@plutos/app/appbridge";
import { startApp } from "@plutos/app";
import "./podcasts.css";

export const CHECK_EVERY_MS = 30 * 60 * 1000;
export const NOW_EVERY_MS = 1000;
const SPEEDS = [80, 100, 120, 150, 180, 200] as const;
const SLEEPS = [0, 15, 30, 60] as const;
const KEEPS = [0, 1, 7, 30] as const;

const ask = (c: PodcastsCall): Promise<unknown> => call<PodcastsCall>(c);
const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

/** "45 s", "12 min", "1 h 5 min". */
export function length(secs: number): string {
  if (secs < 60) return `${Math.max(0, Math.round(secs))} s`;
  const m = Math.round(secs / 60);
  if (m < 60) return `${m} min`;
  const h = Math.floor(m / 60);
  return m % 60 === 0 ? `${h} h` : `${h} h ${m % 60} min`;
}

/** "0:05", "12:30", "1:02:03". */
export function clock(secs: number): string {
  const s = Math.max(0, Math.floor(secs));
  const two = (n: number) => String(n).padStart(2, "0");
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  return h > 0 ? `${h}:${two(m)}:${two(s % 60)}` : `${m}:${two(s % 60)}`;
}

/** "640 KB", "312 MB", "1.2 GB". */
export function size(bytes: number): string {
  const units = ["KB", "MB", "GB", "TB"];
  let v = Math.max(0, bytes) / 1024;
  let i = 0;
  while (v >= 1000 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  const n = v < 10 && i > 0 ? v.toFixed(1).replace(/\.0$/, "") : String(Math.round(v));
  return `${n} ${units[i]}`;
}

/** What is left of an episode, or that it was played. */
export function left(e: PodcastsEpisodeRow): string {
  if (e.played) return "Played";
  if (e.duration === null) return "";
  if (e.position > 0) return `${length(e.duration - e.position)} left`;
  return length(e.duration);
}

function day(secs: number | null): string {
  if (secs === null) return "";
  return new Date(secs * 1000).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
}

type Place = { kind: "new" } | { kind: "downloads" } | { kind: "show"; id: string } | { kind: "follow" };

function Episode({
  e,
  showName,
  getting,
  onPlay,
  onDownload,
  onDelete,
  onPlayed,
}: {
  e: PodcastsEpisodeRow;
  showName: boolean;
  getting: string | null;
  onPlay(e: PodcastsEpisodeRow): void;
  onDownload(e: PodcastsEpisodeRow): void;
  onDelete(e: PodcastsEpisodeRow): void;
  onPlayed(e: PodcastsEpisodeRow, played: boolean): void;
}) {
  const facts = [showName ? e.show_name : "", day(e.published), left(e)].filter(Boolean).join(" · ");
  return (
    <li class={e.played ? "episode played" : "episode"} data-episode={e.episode}>
      <div class="ep-text">
        <h3 dir="auto">
          {e.new ? (
            <>
              <span class="dot" aria-hidden="true" />
              <span class="sr">New: </span>
            </>
          ) : null}
          {e.title}
        </h3>
        <p class="facts">{facts}</p>
        {e.about ? (
          <p class="about" dir="auto">
            {e.about}
          </p>
        ) : null}
      </div>
      <div class="ep-do">
        <button type="button" class="btn go" aria-label={`Play ${e.title}`} onClick={() => onPlay(e)}>
          Play
        </button>
        {getting !== null ? (
          <span class="getting" role="status">
            {getting}
          </span>
        ) : e.downloaded !== null ? (
          <button type="button" class="btn" aria-label={`Delete the download of ${e.title}`} onClick={() => onDelete(e)}>
            Delete download
          </button>
        ) : (
          <button type="button" class="btn" aria-label={`Download ${e.title}`} onClick={() => onDownload(e)}>
            Download
          </button>
        )}
        <button type="button" class="btn quiet" onClick={() => onPlayed(e, !e.played)}>
          {e.played ? "Mark as not played" : "Mark as played"}
        </button>
      </div>
    </li>
  );
}

function Player({ now, onAsk }: { now: PodcastsNow; onAsk(c: PodcastsCall): void }) {
  const p = now.playing;
  if (p === null) return null;
  const max = p.duration ?? Math.max(p.position, 1);
  return (
    <section class="player" aria-label="Playing">
      <div class="np">
        <p class="np-title" dir="auto">
          {p.title}
        </p>
        <p class="np-show" dir="auto">
          {p.show_name}
        </p>
      </div>
      <div class="controls">
        <button type="button" class="btn" aria-label="Back 15 seconds" onClick={() => onAsk({ call: "podcasts_skip", args: { seconds: -15 } })}>
          −15
        </button>
        {p.paused ? (
          <button type="button" class="btn go" onClick={() => onAsk({ call: "podcasts_resume" })}>
            Play
          </button>
        ) : (
          <button type="button" class="btn go" onClick={() => onAsk({ call: "podcasts_pause" })}>
            Pause
          </button>
        )}
        <button type="button" class="btn" aria-label="Forward 30 seconds" onClick={() => onAsk({ call: "podcasts_skip", args: { seconds: 30 } })}>
          +30
        </button>
      </div>
      <div class="where">
        <span class="time">{clock(p.position)}</span>
        <input
          type="range"
          min={0}
          max={max}
          value={p.position}
          aria-label="Position"
          aria-valuetext={`${clock(p.position)} of ${clock(max)}`}
          onChange={(ev) => onAsk({ call: "podcasts_seek", args: { seconds: Number((ev.target as HTMLInputElement).value) } })}
        />
        <span class="time">{p.duration === null ? "" : clock(p.duration)}</span>
      </div>
      <label class="pick">
        Speed
        <select
          value={String(p.speed)}
          onChange={(ev) => onAsk({ call: "podcasts_speed", args: { percent: Number((ev.target as HTMLSelectElement).value) } })}
        >
          {SPEEDS.map((s) => (
            <option key={s} value={String(s)}>
              {`${s / 100}×`}
            </option>
          ))}
        </select>
      </label>
      <label class="pick">
        Sleep
        <select
          value={p.sleep_left === null ? "0" : ""}
          onChange={(ev) => onAsk({ call: "podcasts_sleep", args: { minutes: Number((ev.target as HTMLSelectElement).value) } })}
        >
          {p.sleep_left !== null ? <option value="">{`In ${length(p.sleep_left)}`}</option> : null}
          {SLEEPS.map((m) => (
            <option key={m} value={String(m)}>
              {m === 0 ? "Off" : `${m} min`}
            </option>
          ))}
        </select>
      </label>
    </section>
  );
}

function Podcasts() {
  const [view, setView] = useState<PodcastsView | null>(null);
  const [place, setPlace] = useState<Place>({ kind: "new" });
  const [show, setShow] = useState<PodcastsShowView | null>(null);
  const [now, setNow] = useState<PodcastsNow>({ playing: null, getting: [], problem: null });
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [undo, setUndo] = useState<{ id: string; name: string } | null>(null);
  const [checking, setChecking] = useState(false);
  const [address, setAddress] = useState("");
  const [following, setFollowing] = useState(false);
  const [query, setQuery] = useState("");
  const [hits, setHits] = useState<PodcastsHit[] | null>(null);
  const placeRef = useRef(place);
  placeRef.current = place;

  const refresh = useCallback(async () => {
    try {
      setView((await ask({ call: "podcasts_view" })) as PodcastsView);
      const p = placeRef.current;
      if (p.kind === "show") setShow((await ask({ call: "podcasts_show", args: { show: p.id } })) as PodcastsShowView);
    } catch (e) {
      setError(words(e));
    }
  }, []);

  const check = useCallback(async () => {
    setChecking(true);
    try {
      const c = (await ask({ call: "podcasts_check" })) as PodcastsChecked;
      if (c.checked > 0) {
        setNote(
          c.new > 0
            ? `${c.new === 1 ? "1 new episode" : `${c.new} new episodes`}.`
            : c.failed.length > 0
              ? `Couldn't check ${c.failed.join(", ")}.`
              : "No new episodes.",
        );
      }
    } catch (e) {
      setError(words(e));
    }
    setChecking(false);
    await refresh();
  }, [refresh]);

  // Opening the app is the person's act: check the shows that are due.
  useEffect(() => {
    void refresh().then(check);
    const timer = window.setInterval(() => void check(), CHECK_EVERY_MS);
    return () => window.clearInterval(timer);
  }, [refresh, check]);

  const poll = useCallback(async () => {
    try {
      const n = (await ask({ call: "podcasts_now" })) as PodcastsNow;
      setNow(n);
      if (n.problem !== null) setError(n.problem);
      return n;
    } catch (e) {
      setError(words(e));
      return null;
    }
  }, []);

  // While something plays or downloads, follow it every second.
  const busy = now.playing !== null || now.getting.length > 0;
  useEffect(() => {
    if (!busy) return;
    const timer = window.setInterval(() => {
      void poll().then((n) => {
        if (n !== null && n.playing === null && n.getting.length === 0) void refresh();
      });
    }, NOW_EVERY_MS);
    return () => window.clearInterval(timer);
  }, [busy, poll, refresh]);

  const act = useCallback(
    (c: PodcastsCall, after?: () => void) => {
      setError(null);
      const going = ask(c).then(
        () => {
          after?.();
          void refresh();
          void poll();
        },
        (e: unknown) => setError(words(e)),
      );
      // A download or play answers when the file is in; follow it meanwhile.
      window.setTimeout(() => void poll(), 150);
      return going;
    },
    [refresh, poll],
  );

  const open = (p: Place) => {
    setPlace(p);
    setHits(null);
    setQuery("");
    if (p.kind === "show") {
      setShow(null);
      ask({ call: "podcasts_show", args: { show: p.id } }).then(
        (s) => setShow(s as PodcastsShowView),
        (e: unknown) => setError(words(e)),
      );
    }
  };

  const follow = async (ev: Event) => {
    ev.preventDefault();
    if (address.trim() === "") return;
    setFollowing(true);
    setError(null);
    try {
      const r = (await ask({ call: "podcasts_follow", args: { address } })) as { show: string };
      setAddress("");
      await refresh();
      open({ kind: "show", id: r.show });
    } catch (e) {
      setError(words(e));
    }
    setFollowing(false);
  };

  const search = (text: string) => {
    setQuery(text);
    if (text.trim() === "") {
      setHits(null);
      return;
    }
    ask({ call: "podcasts_search", args: { text } }).then(
      (h) => setHits(h as PodcastsHit[]),
      (e: unknown) => setError(words(e)),
    );
  };

  const gettingOf = (e: PodcastsEpisodeRow): string | null => {
    const g = now.getting.find((x) => x.show === e.show && x.episode === e.episode);
    if (g === undefined) return null;
    if (g.waiting) return "Waiting…";
    return g.total ? `Downloading ${Math.floor((g.done / g.total) * 100)}%` : `Downloading ${size(g.done)}`;
  };

  const episodeProps = {
    onPlay: (e: PodcastsEpisodeRow) => void act({ call: "podcasts_play", args: { show: e.show, episode: e.episode } }),
    onDownload: (e: PodcastsEpisodeRow) => void act({ call: "podcasts_download", args: { show: e.show, episode: e.episode } }),
    onDelete: (e: PodcastsEpisodeRow) => void act({ call: "podcasts_delete_download", args: { show: e.show, episode: e.episode } }),
    onPlayed: (e: PodcastsEpisodeRow, played: boolean) =>
      void act({ call: "podcasts_played", args: { show: e.show, episode: e.episode, played } }),
  };

  const list = (rows: PodcastsEpisodeRow[], showName: boolean) => (
    <ul class="episodes">
      {rows.map((e) => (
        <Episode key={`${e.show} ${e.episode}`} e={e} showName={showName} {...episodeProps} getting={gettingOf(e)} />
      ))}
    </ul>
  );

  let main: JSX.Element;
  if (hits !== null) {
    main = (
      <section aria-labelledby="pane-title">
        <h2 id="pane-title">Found</h2>
        {hits.length === 0 ? <p class="empty">Nothing matches “{query}”.</p> : null}
        <ul class="hits">
          {hits.map((h) => (
            <li key={`${h.show} ${h.episode ?? ""}`}>
              <button type="button" class="hit" onClick={() => open({ kind: "show", id: h.show })}>
                <span dir="auto">{h.title}</span>
                {h.episode !== null ? <span class="facts"> · {h.show_name}</span> : <span class="facts"> · Show</span>}
              </button>
            </li>
          ))}
        </ul>
      </section>
    );
  } else if (place.kind === "follow") {
    main = (
      <section aria-labelledby="pane-title" data-pap-see-only="">
        <h2 id="pane-title">Follow a show</h2>
        <p class="hint">Paste the address of the show's feed. You'll find it on the show's web page, often as “RSS”.</p>
        <form class="follow" onSubmit={follow}>
          <input
            type="text"
            inputMode="url"
            spellcheck={false}
            aria-label="The show's address"
            placeholder="https://"
            value={address}
            onInput={(ev) => setAddress((ev.target as HTMLInputElement).value)}
          />
          <button type="submit" class="btn go" aria-disabled={following ? "true" : undefined}>
            {following ? "Following…" : "Follow"}
          </button>
        </form>
        <p class="hint">Podcasts asks only the shows you follow, over a secure connection, and needs no account.</p>
      </section>
    );
  } else if (place.kind === "downloads") {
    main = (
      <section aria-labelledby="pane-title">
        <h2 id="pane-title">Downloads</h2>
        <p class="facts">{view ? `${size(view.space)} on this computer` : ""}</p>
        <label class="pick">
          Delete played downloads after
          <select
            value={String(view?.keep_days ?? 0)}
            onChange={(ev) => void act({ call: "podcasts_keep", args: { days: Number((ev.target as HTMLSelectElement).value) } })}
          >
            {KEEPS.map((d) => (
              <option key={d} value={String(d)}>
                {d === 0 ? "Never" : d === 1 ? "1 day" : `${d} days`}
              </option>
            ))}
          </select>
        </label>
        {view && view.downloads.length === 0 ? <p class="empty">Downloaded episodes play without the internet. None yet.</p> : null}
        {view ? list(view.downloads, true) : null}
      </section>
    );
  } else if (place.kind === "show") {
    main =
      show === null ? (
        <p class="empty" role="status">
          Opening…
        </p>
      ) : (
        <section aria-labelledby="pane-title">
          <div class="show-head">
            <div>
              <h2 id="pane-title" dir="auto">
                {show.name}
              </h2>
              {show.author ? <p class="facts">{show.author}</p> : null}
            </div>
            <div data-pap-see-only="">
              <button
                type="button"
                class="btn quiet"
                onClick={() => {
                  const gone = { id: show.id, name: show.name };
                  void act({ call: "podcasts_unfollow", args: { show: show.id } }, () => {
                    setUndo(gone);
                    open({ kind: "new" });
                  });
                }}
              >
                Unfollow
              </button>
            </div>
          </div>
          {show.note ? <p class="hint">{show.note}</p> : null}
          {show.about ? (
            <p class="about show-about" dir="auto">
              {show.about}
            </p>
          ) : null}
          {list(show.episodes, false)}
        </section>
      );
  } else {
    main = (
      <section aria-labelledby="pane-title">
        <div class="show-head">
          <h2 id="pane-title">New</h2>
          {view && view.new.length > 0 ? (
            <button type="button" class="btn quiet" onClick={() => void act({ call: "podcasts_clear_new" })}>
              Clear
            </button>
          ) : null}
        </div>
        {view && view.shows.length === 0 ? (
          <p class="empty">You don't follow any shows yet. Choose “Follow a show…” to start.</p>
        ) : view && view.new.length === 0 ? (
          <p class="empty">Nothing new.</p>
        ) : null}
        {view ? list(view.new, true) : null}
      </section>
    );
  }

  return (
    <div class="podcasts">
      <nav class="side" aria-label="Podcasts">
        <input
          type="search"
          class="search"
          aria-label="Search shows and episodes"
          placeholder="Search"
          value={query}
          onInput={(ev) => search((ev.target as HTMLInputElement).value)}
        />
        <ul class="places">
          <li>
            <button type="button" aria-current={place.kind === "new" && hits === null ? "page" : undefined} onClick={() => open({ kind: "new" })}>
              New{view && view.new.length > 0 ? <span class="count">{view.new.length}</span> : null}
            </button>
          </li>
          <li>
            <button type="button" aria-current={place.kind === "downloads" && hits === null ? "page" : undefined} onClick={() => open({ kind: "downloads" })}>
              Downloads
            </button>
          </li>
        </ul>
        <h2 class="side-title">Shows</h2>
        <ul class="places shows">
          {(view?.shows ?? []).map((s) => (
            <li key={s.id}>
              <button
                type="button"
                aria-current={place.kind === "show" && place.id === s.id && hits === null ? "page" : undefined}
                onClick={() => open({ kind: "show", id: s.id })}
              >
                <span dir="auto">{s.name}</span>
                {s.new > 0 ? <span class="count">{s.new}</span> : null}
              </button>
            </li>
          ))}
        </ul>
        <div class="side-do">
          <div data-pap-see-only="">
            <button type="button" class="btn" onClick={() => open({ kind: "follow" })}>
              Follow a show…
            </button>
            <button
              type="button"
              class="btn quiet"
              onClick={() =>
                void ask({ call: "podcasts_import" }).then(
                  (r) => {
                    const got = r as { added: number; already: number; skipped: number } | null;
                    if (got !== null) {
                      setNote(`Followed ${got.added} ${got.added === 1 ? "show" : "shows"}.${got.skipped > 0 ? ` ${got.skipped} couldn't be used.` : ""}`);
                      void check();
                    }
                  },
                  (e: unknown) => setError(words(e)),
                )
              }
            >
              Import a list…
            </button>
          </div>
          <button
            type="button"
            class="btn quiet"
            onClick={() =>
              void ask({ call: "podcasts_export" }).then(
                (saved) => saved === true && setNote("Your list of shows is saved."),
                (e: unknown) => setError(words(e)),
              )
            }
          >
            Export a list…
          </button>
          <button type="button" class="btn quiet" aria-disabled={checking ? "true" : undefined} onClick={() => !checking && void check()}>
            {checking ? "Checking…" : "Check now"}
          </button>
        </div>
      </nav>
      <main class="pane">
        {error !== null ? (
          <p class="error" role="alert">
            {error}
          </p>
        ) : null}
        {note !== null ? (
          <p class="note" role="status">
            {note}
            <button type="button" class="link" aria-label="Dismiss" onClick={() => setNote(null)}>
              ×
            </button>
          </p>
        ) : null}
        {undo !== null ? (
          <p class="note" role="status">
            {`You stopped following ${undo.name}.`}
            <button
              type="button"
              class="link"
              onClick={() => void act({ call: "podcasts_restore", args: { show: undo.id } }, () => setUndo(null))}
            >
              Undo
            </button>
          </p>
        ) : null}
        {main}
      </main>
      <Player now={now} onAsk={(c) => void act(c)} />
    </div>
  );
}

startApp(() => <Podcasts />, { look: "light" });
