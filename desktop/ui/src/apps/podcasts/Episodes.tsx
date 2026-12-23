import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import type { AppCall } from "../../gen/apps/AppCall";
import type { PodcastsDownload } from "../../gen/apps/PodcastsDownload";
import type { PodcastsEpisode } from "../../gen/apps/PodcastsEpisode";
import type { PodcastsListReply } from "../../gen/apps/PodcastsListReply";
import type { PodcastsPlayer } from "../../gen/apps/PodcastsPlayer";
import type { PodcastsView } from "../../gen/apps/PodcastsView";
import type { PodcastsWhich } from "../../gen/apps/PodcastsWhich";
import { appCall } from "@plutos/app/appbridge";
import { fmtSize } from "../files/words";
import { Art, Glyph } from "./Art";
import { AskFirst, Getting } from "./Download";
import { clock, day, minutes, words } from "./words";

/** How many episodes are listed at first, and with each "Show more". */
export const PAGE = 100;

/** After how many days played downloads can be deleted. */
const KEEP: [number, string][] = [
  [1, "1 day after download"],
  [7, "1 week after download"],
  [30, "1 month after download"],
  [0, "Never"],
];

const DELETE = {
  text: "Delete this download? You can download it again while the show still has it.",
  no: "Keep it",
  yes: "Delete it",
};
const NO_PLAY = {
  text: "This computer can't play this kind of episode. You could only copy the file to another one.",
  no: "Don't download",
  yes: "Download anyway",
};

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
  /** Its download, until it is here. */
  download: PodcastsDownload | undefined;
  player: PodcastsPlayer | null;
  send(call: AppCall): void;
}

function Row({ e, from, mark, download, player, send }: RowProps) {
  const [open, setOpen] = useState(false);
  const [asks, setAsks] = useState(false);
  const key = useRef<HTMLButtonElement>(null);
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
    e.bytes === null ? null : `Downloaded, ${fmtSize(e.bytes)}`,
    e.can_play ? null : "Can't be played on this computer",
  ].filter((f) => f !== null);

  const get = () => send({ call: "podcasts_download", args });
  const drop = () => send({ call: "podcasts_remove_download", args });
  const [does, glyph, act] = download
    ? (["Cancel the download of", "stop", drop] as const)
    : e.bytes === null
      ? (["Download", "get", e.can_play ? get : () => setAsks(true)] as const)
      : (["Delete the download of", "bin", () => setAsks(true)] as const);

  return (
    <li class={on ? "episode on" : "episode"}>
      <button
        type="button"
        class="key play"
        aria-label={`${plays ? "Pause" : "Play"} ${title}`}
        onClick={() => send(plays ? { call: "podcasts_pause" } : { call: "podcasts_play", args })}
      >
        <Glyph of={plays ? "pause" : "play"} />
      </button>
      <div class="text">
        <button type="button" class="title" aria-expanded={open} onClick={toggle}>
          <span dir="auto">{title}</span>
        </button>
        <p class="facts" dir="auto">
          {mark && e.new ? <span class="new">New</span> : null}
          {facts.join(" · ")}
        </p>
        {download ? <Getting d={download} title={title} onAgain={get} /> : null}
        {asks && glyph !== "stop" ? (
          <AskFirst
            name={`${does} ${title}?`}
            {...(glyph === "bin" ? DELETE : NO_PLAY)}
            onAnswer={(yes) => {
              setAsks(false);
              key.current?.focus();
              if (yes) (glyph === "bin" ? drop : get)();
            }}
          />
        ) : null}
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
      <button ref={key} type="button" class="key" aria-label={`${does} ${title}`} onClick={act}>
        <Glyph of={glyph} />
      </button>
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
  const kept = which === "downloads";
  const downloads = new Map(view.downloads.map((d) => [`${d.show} ${d.episode}`, d]));
  const days = view.keep_days ?? 0;
  const found = (list?.shows ?? []).flatMap((id) => named.get(id) ?? []);
  const none = list !== null && list.total === 0 && found.length === 0;

  return (
    <section ref={section} class="main" aria-labelledby="main-title">
      <header class="head">
        {one ? <Art show={one} name={one.name} /> : null}
        <div class="text">
          <h2 id="main-title" tabIndex={-1} dir="auto">
            {one?.name ?? (search ? "Found" : kept ? "Downloads" : "New episodes")}
          </h2>
          {kept && view.space > 0 ? <p class="facts">{fmtSize(view.space)} on this computer</p> : null}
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
        {kept ? (
          <label class="pick">
            <span>Delete played ones</span>
            <select
              data-pap-key="podcasts.keep"
              value={days}
              onChange={(e) => send({ call: "podcasts_keep_days", args: { days: Number(e.currentTarget.value) || null } })}
            >
              {KEEP.some(([d]) => d === days) ? null : <option value={days}>{days} days after download</option>}
              {KEEP.map(([d, after]) => (
                <option key={d} value={d}>
                  {after}
                </option>
              ))}
            </select>
          </label>
        ) : null}
      </header>
      {kept && view.downloads.length > 0 ? (
        <p class="help">Downloads go on while Podcasts is open, and pick up where they stopped when you open it again.</p>
      ) : null}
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
              download={downloads.get(`${e.show} ${e.id}`)}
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
              : kept
                ? "Nothing is downloaded. Use the arrow beside an episode to keep it on this computer, and listen without the internet."
                : "Nothing new. Choose a show to see all its episodes."}
      </p>
    </section>
  );
}
