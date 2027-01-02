// The parts the store's pages share. Listings are data: names and summaries
// are shown as text and trigger nothing.
import type { ComponentChildren, Ref } from "preact";
import { useId } from "preact/hooks";
import { Button } from "@plutos/app/components/Button";
import { useStore } from "./state";
import {
  type BlockView,
  type CardView,
  dayText,
  type EntryView,
  type EventView,
  isSource,
  plainVersion,
  type Rating,
  type Reach,
  type RowView,
  type Source,
  sourceKey,
  waitingWords,
} from "./types";

export function Icon({ src, big }: { src: string; big?: boolean }) {
  const side = big ? 104 : 48;
  return <img class={big ? "app-icon big" : "app-icon"} src={src} alt="" width={side} height={side} />;
}

/** A heading and what is under it, perhaps with a way to all of it. */
export function Section({ title, more, headingRef, children }: { title: string; more?: ComponentChildren; headingRef?: Ref<HTMLHeadingElement>; children: ComponentChildren }) {
  const id = useId();
  return (
    <section class="section" aria-labelledby={id}>
      {more ? (
        <div class="title-line">
          <h2 id={id} ref={headingRef} tabIndex={headingRef ? -1 : undefined}>
            {title}
          </h2>
          {more}
        </div>
      ) : (
        <h2 id={id} ref={headingRef} tabIndex={headingRef ? -1 : undefined}>
          {title}
        </h2>
      )}
      {children}
    </section>
  );
}

/** The question waiting on the dock, when it is about this app. */
export function Waiting({ id }: { id: string }) {
  const { pending } = useStore();
  return pending?.key === id ? (
    <p class={pending.waiting ? "waiting needs" : "waiting"} role="status">
      {waitingWords(pending)}
    </p>
  ) : null;
}

export const Quiet = ({ children }: { children: ComponentChildren }) => (
  <p class="hint" role="status">
    {children}
  </p>
);

/** Words for a list that couldn't be got, and a way to ask again. */
export function Failed({ text, again }: { text: string; again(): void }) {
  return (
    <div class="failed">
      <p class="error" role="alert">
        {text}
      </p>
      <Button data-pap-key="store.again" onClick={again}>
        Try again
      </Button>
    </div>
  );
}

/** What couldn't be reached, and whether this is an older list. */
export function Notes({ reach, old }: { reach?: Reach | null; old?: string | null }) {
  const lines = [reach?.offline_line, reach?.snap_line, old].filter((l) => typeof l === "string" && l !== "");
  return (
    <>
      {lines.map((l) => (
        <p key={l} class="note" role="status">
          {l}
        </p>
      ))}
    </>
  );
}

/** The one thing to do with an app now: update it, open it or install it.
    `opens` leaves updating to the list of updates above. */
export function AppButton({ entry, primary, busy, opens }: { entry: Pick<EntryView, "source" | "id" | "name">; primary?: boolean; busy?: boolean; opens?: boolean }) {
  const store = useStore();
  if (!isSource(entry.source)) return null;
  const source: Source = entry.source;
  const { id, name } = entry;
  const key = sourceKey(source, id);
  const app = store.here.get(key);
  // On an app's own page the button is just the word; in a list it says of what.
  const label = (verb: string) => (primary ? undefined : `${verb} ${name}`);
  const common = { primary, class: "act" };
  const asking = store.pending !== null || store.updatingAll;
  if (app && !opens && store.newer.has(key)) {
    return (
      <Button
        {...common}
        busy={asking}
        aria-label={label("Update")}
        data-pap-key={`store.update.${key}`}
        onClick={() => store.ask(key, "update", { call: "store_update", args: { source, id } })}
      >
        Update
      </Button>
    );
  }
  if (app?.can_open) {
    return (
      <Button
        {...common}
        busy={store.pending?.key === key}
        aria-label={label("Open")}
        data-pap-key={`store.open.${key}`}
        onClick={() => store.launch(source, id)}
      >
        Open
      </Button>
    );
  }
  if (app) return <span class="installed-mark">Installed</span>;
  return (
    <Button
      {...common}
      // Until the installed list is here, "Install" could be wrong.
      busy={asking || busy || store.installed === null}
      aria-label={label("Install")}
      data-pap-key={`store.install.${key}`}
      onClick={() => store.ask(key, "install", { call: "store_install", args: { source, id } })}
    >
      Install
    </Button>
  );
}

/** One app in a list: it opens the app's page, with what to do at the end. */
export function Row({
  entry,
  row,
  line,
  meta,
  title,
  note,
  end,
  rank,
  place = "",
  waits = true,
}: {
  entry: EntryView;
  row?: RowView | null;
  line?: ComponentChildren;
  meta?: boolean;
  /** In place of the app's name alone. */
  title?: string;
  /** A quiet line of ours under the app's own words. */
  note?: string;
  end?: ComponentChildren;
  /** Its number in a chart. */
  rank?: number;
  /** Tells the rows of one app in two lists apart. */
  place?: string;
  /** Says when a question about it waits; once is enough on a page. */
  waits?: boolean;
}) {
  const { open } = useStore();
  const key = sourceKey(entry.source, entry.id);
  const under = line ?? entry.summary;
  return (
    <li class="row">
      <button type="button" class="row-main" data-open={`${place}${key}`} data-pap-key={`store.app.${place}${key}`} onClick={() => open(entry, row)}>
        {rank ? <span class="rank">{rank}</span> : null}
        <Icon src={entry.icon} />
        <span class="row-text">
          <span class="row-name" data-part="name" dir="auto">
            {title ?? entry.name}
          </span>
          {under !== "" ? (
            // The app's own words go their own way; a line of ours goes the page's.
            <span class="row-sum" dir={typeof under === "string" ? "auto" : undefined}>
              {under}
            </span>
          ) : null}
          {note ? (
            <span class="row-meta">
              <span dir="auto">{note}</span>
            </span>
          ) : null}
          {meta ? (
            <span class="row-meta">
              <span class="source" data-part="source">
                {entry.source_label}
              </span>
              {entry.verified ? <span class="verified">Verified publisher</span> : null}
              {entry.size_text !== "" ? <span>{entry.size_text}</span> : null}
            </span>
          ) : null}
        </span>
      </button>
      <span class="row-end">{end === undefined ? <AppButton entry={entry} /> : end}</span>
      {waits ? <Waiting id={key} /> : null}
      {row && row.others.length > 0 ? (
        <div class="also" role="group" aria-label={`${entry.name} is also in`}>
          <span class="also-label">Also in:</span>
          {row.others.map((o) => (
            <button key={o.source} type="button" class="chip" data-open={sourceKey(o.source, o.id)} onClick={() => open(o, row)}>
              {o.source_label}
            </button>
          ))}
        </div>
      ) : null}
    </li>
  );
}

const STAR = "M12 2.6l2.9 6 6.5.9-4.7 4.6 1.1 6.5L12 17.5l-5.8 3.1 1.1-6.5L2.6 9.5l6.5-.9z";
const FIVE = [0, 1, 2, 3, 4];

/** Five stars, filled as far as the average goes. They only decorate: the
    number beside them says it. */
function Stars({ average }: { average: number }) {
  const five = (
    <svg viewBox="0 0 120 24" width="75" height="15" fill="currentColor">
      {FIVE.map((i) => (
        <path key={i} d={STAR} transform={`translate(${i * 24} 0)`} />
      ))}
    </svg>
  );
  return (
    <span class="stars" aria-hidden="true">
      {five}
      <span class="stars-on" style={{ width: `${average * 20}%` }}>
        {five}
      </span>
    </span>
  );
}

/** One figure after the point, as the ratings are read: 4.0, not 4. */
export const averageText = (r: Rating) => r.average.toLocaleString(undefined, { minimumFractionDigits: 1, maximumFractionDigits: 1 });
export const ratingsText = (r: Rating) => `${r.count.toLocaleString()} ${r.count === 1 ? "rating" : "ratings"}`;
export const RATED_BY = "Ratings are from the Open Desktop Ratings Service. People on many Linux systems send them.";

export const StarLine = ({ rating }: { rating: Rating }) => (
  <span class="star-line">
    <Stars average={rating.average} />
    <span>{averageText(rating)}</span>
    <span class="sr-only"> out of 5, </span>
    {/* The number stays before its word on a right-to-left page. */}
    <span dir="auto">{ratingsText(rating)}</span>
  </span>
);

/** Apps in columns, as many as fit. */
export const Rows = ({ label, apps }: { label: string; apps: EntryView[] }) => (
  <ul class="rows cols" aria-label={label}>
    {apps.map((a) => (
      <Row key={sourceKey(a.source, a.id)} entry={a} />
    ))}
  </ul>
);

/** The day of a version, in the picture's corner. The number stays before the
    month on a right-to-left page; the corner is the page's. */
export const Day = ({ text }: { text: string }) => (
  <span class="card-day">
    <span dir="auto">{text}</span>
  </span>
);

/** An app as a picture with its name over a dark shade; without a picture,
    its icon on the same dark. */
export function Card({ card, label, big, event }: { card: CardView; label?: string; big?: boolean; event?: EventView }) {
  const { open, go } = useStore();
  const key = sourceKey(card.source, card.id);
  return (
    <button type="button" class={big ? "card big" : "card"} data-open={`card.${key}`} data-pap-key={`store.card.${key}`} onClick={() => (event ? go({ kind: "event", event }) : open(card))}>
      {card.picture ? <img class="card-pic" src={card.picture.src} alt="" /> : <Icon src={card.icon} />}
      {event ? <Day text={dayText(event.date_unix)} /> : null}
      <span class="card-words">
        {label ? <span class="card-label">{label}</span> : null}
        <span class="card-name" dir="auto">
          {event ? eventTitle(event) : card.name}
        </span>
        <span class="card-sum" dir="auto">
          {event ? event.line : card.summary}
        </span>
      </span>
    </button>
  );
}

/** "Little Harbour 3.2". */
export const eventTitle = (e: EventView) => `${e.name} ${plainVersion(e.version)}`.trim();

/** New versions as rows: which one, what is new, and its day. A row opens
    the app's page, which has the notes. `also` has the apps that have a row
    of their own on the page already. */
export const EventRows = ({ label, events, also }: { label: string; events: EventView[]; also?: Set<string> }) => (
  <ul class="rows cols" aria-label={label}>
    {events.map((e) => {
      const key = sourceKey(e.source, e.id);
      return <Row key={key} entry={e} place="new." waits={!also?.has(key)} title={eventTitle(e)} line={e.line} note={dayText(e.date_unix)} />;
    })}
  </ul>
);

/** The newest versions on a page about more than them, or nothing. */
export function News({ events, also }: { events: EventView[]; also: Set<string> }) {
  const { show } = useStore();
  if (events.length === 0) return null;
  const more = (
    <button type="button" class="link" data-pap-key="store.all_events" onClick={() => show("events")}>
      All events
    </button>
  );
  return (
    <Section title="New versions" more={more}>
      <EventRows label="New versions" events={events} also={also} />
    </Section>
  );
}

/** An app's own words: paragraphs, small headings and lists, as text. */
export function Blocks({ blocks }: { blocks: BlockView[] }) {
  const groups: { kind: BlockView["kind"]; texts: string[] }[] = [];
  for (const b of blocks) {
    const last = groups[groups.length - 1];
    if (b.kind === "item" && last?.kind === "item") last.texts.push(b.text);
    else groups.push({ kind: b.kind, texts: [b.text] });
  }
  return (
    <div class="blocks" dir="auto">
      {groups.map((g, i) =>
        g.kind === "item" ? (
          <ul key={i}>
            {g.texts.map((t, j) => (
              <li key={j}>{t}</li>
            ))}
          </ul>
        ) : (
          <p key={i} class={g.kind === "heading" ? "blocks-head" : undefined}>
            {g.texts[0]}
          </p>
        ),
      )}
    </div>
  );
}
