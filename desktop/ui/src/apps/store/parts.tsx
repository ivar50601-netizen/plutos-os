// The parts the store's pages share. Listings are data: names and summaries
// are shown as text and trigger nothing.
import type { ComponentChildren } from "preact";
import { useId } from "preact/hooks";
import { Button } from "@plutos/app/components/Button";
import { useStore } from "./state";
import {
  type BlockView,
  type CardView,
  type EntryView,
  isSource,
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

/** A heading and what is under it. */
export function Section({ title, children }: { title: string; children: ComponentChildren }) {
  const id = useId();
  return (
    <section class="section" aria-labelledby={id}>
      <h2 id={id}>{title}</h2>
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
export function Row({ entry, row, line, meta, end }: { entry: EntryView; row?: RowView | null; line?: string; meta?: boolean; end?: ComponentChildren }) {
  const { open } = useStore();
  const key = sourceKey(entry.source, entry.id);
  const under = line ?? entry.summary;
  return (
    <li class="row">
      <button type="button" class="row-main" data-open={key} data-pap-key={`store.app.${key}`} onClick={() => open(entry, row)}>
        <Icon src={entry.icon} />
        <span class="row-text">
          <span class="row-name" data-part="name" dir="auto">
            {entry.name}
          </span>
          {under !== "" ? (
            <span class="row-sum" dir="auto">
              {under}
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
      <Waiting id={key} />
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

/** Apps in columns, as many as fit. */
export const Rows = ({ label, apps }: { label: string; apps: EntryView[] }) => (
  <ul class="rows cols" aria-label={label}>
    {apps.map((a) => (
      <Row key={sourceKey(a.source, a.id)} entry={a} />
    ))}
  </ul>
);

/** An app as a picture with its name over a dark shade; without a picture,
    its icon on the same dark. */
export function Card({ card, label, big }: { card: CardView; label?: string; big?: boolean }) {
  const { open } = useStore();
  const key = sourceKey(card.source, card.id);
  return (
    <button type="button" class={big ? "card big" : "card"} data-open={`card.${key}`} data-pap-key={`store.card.${key}`} onClick={() => open(card)}>
      {card.picture ? <img class="card-pic" src={card.picture.src} alt="" /> : <Icon src={card.icon} />}
      <span class="card-words">
        {label ? <span class="card-label">{label}</span> : null}
        <span class="card-name" dir="auto">
          {card.name}
        </span>
        <span class="card-sum" dir="auto">
          {card.summary}
        </span>
      </span>
    </button>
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
