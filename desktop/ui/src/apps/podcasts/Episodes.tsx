import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import type { AppCall } from "../../gen/apps/AppCall";
import type { PodcastsEpisode } from "../../gen/apps/PodcastsEpisode";
import type { PodcastsListReply } from "../../gen/apps/PodcastsListReply";
import type { PodcastsPlayer } from "../../gen/apps/PodcastsPlayer";
import type { PodcastsView } from "../../gen/apps/PodcastsView";
import type { PodcastsWhich } from "../../gen/apps/PodcastsWhich";
import { appCall } from "@plutos/app/appbridge";
import { Art, Glyph } from "./Art";
import { clock, day, minutes, words } from "./words";

/** How many episodes are listed at first, and with each "Show more". */
export const PAGE = 100;

/** How far someone got in an episode, or how long it is. */
function left(e: PodcastsEpisode, at: number): string | null {
  if (at > 0) return e.length_s === null ? `Stopped at ${clock(at)}` : `${minutes(e.length_s - at)} left`;
  if (e.played) return "Played";
  return e.length_s === null ? null : minutes(e.length_s);
}

interface RowProps {
  e: PodcastsEpisode;
  /** The show's name, in a list of several shows. */
  from: string | null;
  /** New ones are marked, unless all of them are. */
  mark: boolean;
  player: PodcastsPlayer | null;
  send(call: AppCall): void;
}

function Row({ e, from, mark, player, send }: RowProps) {
  const [open, setOpen] = useState(false);
  const [about, setAbout] = useState<string | null>(null);
  const on = player !== null && player.show === e.show && player.episode === e.id;
  const plays = on && player.play !== "paused";
  const title = e.title || "Untitled episode";
  const args = { show: e.show, episode: e.id };

  const toggle = () => {
    setOpen(!open);
    if (!open && about === null) {
      appCall({ call: "podcasts_about", args }).then(
        (text) => setAbout(String(text)),
        (why: unknown) => setAbout(words(why)),
      );
    }
  };

  const facts = [
    from,
    e.published === null ? null : day(e.published),
    left(e, on ? player.position_s : e.position_s),
  ].filter((f) => f !== null);

  return (
    <li class={on ? "episode on" : "episode"}>
      <button
        type="button"
        class="key play"
        aria-label={`${plays ? "Pause" : "Play"} ${title}`}
        onClick={() => send(plays ? { call: "podcasts_pause" } : { call: "podcasts_play", args })}
      >
        <Glyph pause={plays} />
      </button>
      <div class="text">
        <button type="button" class="title" aria-expanded={open} onClick={toggle}>
          <span dir="auto">{title}</span>
        </button>
        <p class="facts" dir="auto">
          {mark && e.new ? <span class="new">New</span> : null}
          {facts.join(" · ")}
        </p>
        {open ? (
          <div class="about">
            <p dir="auto">{about === null ? "Loading…" : about === "" ? "The show says nothing about this episode." : about}</p>
            <button
              type="button"
              class="quiet"
              onClick={() => send({ call: "podcasts_set_played", args: { ...args, played: !e.played } })}
            >
              {e.played ? "Mark as not played" : "Mark as played"}
            </button>
          </div>
        ) : null}
      </div>
    </li>
  );
}

interface Props {
  which: PodcastsWhich;
  view: PodcastsView;
  send(call: AppCall): void;
  onShow(id: string): void;
  onUnfollow(id: string, name: string): void;
  onError(why: string): void;
}

export function Episodes({ which, view, send, onShow, onUnfollow, onError }: Props) {
  const [many, setMany] = useState(PAGE);
  const [list, setList] = useState<PodcastsListReply | null>(null);
  const [told, setTold] = useState(false);
  const section = useRef<HTMLElement>(null);
  const rows = useRef<HTMLUListElement>(null);
  const shown = useRef<number | null>(null);
  const inside = section.current?.contains(document.activeElement) === true;
  // The keyboard goes on with what "Show more" added, and never stays on something that is gone.
  useLayoutEffect(() => {
    const next = shown.current === null ? null : rows.current?.children[shown.current];
    if (next) {
      shown.current = null;
      next.querySelector<HTMLElement>(".title")?.focus();
    } else if (inside && document.activeElement === document.body) {
      document.getElementById("main-title")?.focus();
    }
  });
  useEffect(() => {
    let live = true;
    appCall({ call: "podcasts_list", args: { which, many } }).then(
      (r) => live && setList(r as PodcastsListReply),
      (e: unknown) => live && onError(words(e)),
    );
    return () => {
      live = false;
    };
  }, [many, view.revision]);

  const named = new Map(view.shows.map((s) => [s.id, s]));
  const one = typeof which === "object" && "show" in which ? named.get(which.show) : undefined;
  const search = typeof which === "object" && "search" in which;
  const found = (list?.shows ?? []).flatMap((id) => named.get(id) ?? []);
  const none = list !== null && list.total === 0 && found.length === 0;

  return (
    <section ref={section} class="main" aria-labelledby="main-title">
      <header class="head">
        {one ? <Art show={one} name={one.name} /> : null}
        <div class="text">
          <h2 id="main-title" tabIndex={-1} dir="auto">
            {one?.name ?? (search ? "Found" : "New episodes")}
          </h2>
          {list?.about?.author ? (
            <p class="facts" dir="auto">
              {list.about.author}
            </p>
          ) : null}
        </div>
        {one ? (
          <button type="button" class="quiet" data-pap-key="podcasts.unfollow" onClick={() => onUnfollow(one.id, one.name)}>
            Unfollow
          </button>
        ) : null}
        {which === "new" && view.new > 0 ? (
          <button type="button" class="quiet" data-pap-key="podcasts.clear_new" onClick={() => send({ call: "podcasts_clear_new" })}>
            Clear this list
          </button>
        ) : null}
      </header>
      {list?.about?.problem ? <p class="error">{list.about.problem}</p> : null}
      {list?.about?.text ? (
        <div class="about">
          <button type="button" class="title" aria-expanded={told} onClick={() => setTold(!told)}>
            About this show
          </button>
          {told ? <p dir="auto">{list.about.text}</p> : null}
        </div>
      ) : null}
      {found.length > 0 ? (
        <ul class="shows" aria-label="Shows">
          {found.map((s) => (
            <li key={s.id}>
              <button type="button" class="row" onClick={() => onShow(s.id)}>
                <Art show={s} name={s.name} />
                <span class="name" dir="auto">
                  {s.name}
                </span>
              </button>
            </li>
          ))}
        </ul>
      ) : null}
      {list && list.episodes.length > 0 ? (
        <ul ref={rows} class="episodes" aria-label="Episodes">
          {list.episodes.map((e) => (
            <Row
              key={`${e.show} ${e.id}`}
              e={e}
              from={one ? null : (named.get(e.show)?.name ?? null)}
              mark={which !== "new"}
              player={view.player}
              send={send}
            />
          ))}
        </ul>
      ) : null}
      {list && list.total > list.episodes.length ? (
        <button
          type="button"
          class="quiet"
          onClick={() => {
            shown.current = list.episodes.length;
            setMany(many + PAGE);
          }}
        >
          Show more
        </button>
      ) : null}
      <p class="none" role="status">
        {!none
          ? ""
          : one
            ? "This show has no episodes yet."
            : search
              ? "Nothing found. Try fewer or other words."
              : "Nothing new. Choose a show to see all its episodes."}
      </p>
    </section>
  );
}
