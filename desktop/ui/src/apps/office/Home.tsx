// Office's start page: "What are you making?", the Ask field, new files and
// templates, and the recent files with a filter by kind. Every tile is a picture
// of what is in the file. It makes nothing itself: every choice is handed to the
// window, which opens a tab.
import type { ComponentChildren } from "preact";
import { useRef, useState } from "preact/hooks";
import { Icon } from "@plutos/app/components/Icon";
import { KIND_NAME, KINDS, TEMPLATES, type Kind, type TemplateId } from "./model";
import { BLANK, Picture, type Preview, TEMPLATE_PICTURE, WHY } from "./picture";

export interface RecentFile {
  token: string;
  name: string;
  kind: Kind;
  /** Unix seconds. */
  modified: number;
}

type Filter = "all" | Kind;

const FILTERS: { id: Filter; label: string }[] = [
  { id: "all", label: "All" },
  { id: "doc", label: "Documents" },
  { id: "sheet", label: "Spreadsheets" },
  { id: "slides", label: "Presentations" },
];

/** The templates in the first row, beside the three empty files; the others are
 * one press away, so that the recent files stay in sight. */
const FIRST: readonly TemplateId[] = ["letter", "budget", "invoice"];

/** "20 minutes ago", "2 hours ago", "Yesterday", or the date (its year when it is another one). */
export function ago(modified: number, now: number): string {
  const s = Math.max(0, now - modified);
  if (s < 60) return "Just now";
  if (s < 3600) return `${Math.floor(s / 60)} minute${s < 120 ? "" : "s"} ago`;
  if (s < 86_400) return `${Math.floor(s / 3600)} hour${s < 7200 ? "" : "s"} ago`;
  if (s < 172_800) return "Yesterday";
  const d = new Date(modified * 1000);
  const year = d.getFullYear() === new Date(now * 1000).getFullYear() ? undefined : "numeric";
  return d.toLocaleDateString(undefined, { day: "numeric", month: "long", year });
}

/** A file's name without Plutos's own ending: the picture says what it is. */
const plainName = (name: string): string => name.replace(/\.pikko(doc|sheet|slides)$/i, "") || name;

/** A template's name inside a sentence: "letter", but "CV" stays as it is. */
const inWords = (name: string): string => (name === name.toUpperCase() ? name : name.toLowerCase());

interface TileProps {
  kind: Kind;
  name: string;
  small: ComponentChildren;
  picture: ComponentChildren;
  /** What a screen reader calls it, when that isn't what it shows. */
  label?: string;
  title?: string;
  template?: TemplateId;
  onPress(): void;
}

function Tile(p: TileProps) {
  return (
    <li>
      <button type="button" class="tile" data-kind={p.kind} data-template={p.template} aria-label={p.label} title={p.title} onClick={p.onPress}>
        <span class="tile-art">{p.picture}</span>
        <span class="tile-name">{p.name}</span>
        <span class="tile-small">{p.small}</span>
      </button>
    </li>
  );
}

const art = (picture: ComponentChildren) => (
  <span class="art" aria-hidden="true">
    {picture}
  </span>
);

interface Props {
  recent: RecentFile[] | null;
  /** The recent files' pictures, by token; one that isn't here yet is on its way. */
  pictures: ReadonlyMap<string, Preview>;
  /** Unix seconds, for the times. */
  now: number;
  /** Something to say above the tiles (a file that can't be opened, no room). */
  notice: { text: string; bad: boolean } | null;
  /** The assistant is making a document from the Ask field. */
  making: string | null;
  onNew(kind: Kind): void;
  onTemplate(id: TemplateId): void;
  onOpen(file: RecentFile): void;
  onPick(): void;
  onAsk(text: string): void;
}

export function Home(p: Props) {
  const [filter, setFilter] = useState<Filter>("all");
  const [more, setMore] = useState(false);
  const ask = useRef<HTMLInputElement>(null);
  const rows = (p.recent ?? []).filter((r) => filter === "all" || r.kind === filter);
  const send = () => {
    const text = ask.current?.value.trim() ?? "";
    if (text !== "") p.onAsk(text);
  };
  const template = (id: TemplateId) => {
    const t = TEMPLATES.find((x) => x.id === id);
    if (!t) return null;
    return (
      <Tile
        key={t.id}
        kind={t.kind}
        name={t.name}
        small="Template"
        picture={art(<Picture of={TEMPLATE_PICTURE[t.id]} />)}
        label={`New ${inWords(t.name)}, from a template`}
        title={`${KIND_NAME[t.kind]}. ${t.hint}`}
        template={t.id}
        onPress={() => p.onTemplate(t.id)}
      />
    );
  };
  return (
    <div class="office-home" role="tabpanel" aria-label="Home" id="office-panel-home">
      <div class="home-head">
        <h1 tabIndex={-1}>What are you making?</h1>
        <button type="button" class="soft-key" onClick={p.onPick}>
          <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M4 8a2 2 0 0 1 2-2h4l2 2h6a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2z" />
          </svg>
          Open a file
        </button>
      </div>
      <form
        class="ask"
        onSubmit={(e) => {
          e.preventDefault();
          send();
        }}
      >
        <span class="ask-mark" aria-hidden="true">
          <Icon name="search" />
        </span>
        <input ref={ask} type="text" aria-label="Ask for something to make" placeholder="Describe it, like “a letter to my landlord”" maxLength={2000} />
        <button type="submit" class="make" disabled={p.making !== null}>
          Make it
        </button>
      </form>
      <p class="home-notice making" role="status" hidden={p.making === null}>
        {p.making}
      </p>
      <p class="home-notice" role="status" data-bad={p.notice?.bad ? "true" : "false"} hidden={p.notice === null}>
        {p.notice?.text}
      </p>
      <section aria-label="Start something new">
        <div class="row-head">
          <h2>Start something new</h2>
          <button type="button" class="chip" aria-expanded={more} aria-controls="office-new" onClick={() => setMore(!more)}>
            {more ? "Fewer templates" : "More templates"}
          </button>
        </div>
        <ul class="tiles" id="office-new">
          {KINDS.map((k) => (
            <Tile
              key={k}
              kind={k}
              name={KIND_NAME[k]}
              small="Blank"
              picture={art(<Picture of={BLANK[k]} />)}
              label={`New ${KIND_NAME[k].toLowerCase()}`}
              onPress={() => p.onNew(k)}
            />
          ))}
          {FIRST.map(template)}
          {more && TEMPLATES.filter((t) => !FIRST.includes(t.id)).map((t) => template(t.id))}
        </ul>
      </section>
      <section class="recent" aria-label="Recent files">
        <div class="row-head">
          <h2>Recent</h2>
          <div role="radiogroup" aria-label="Show" class="filters">
            {FILTERS.map((f) => (
              <button type="button" role="radio" aria-checked={filter === f.id} class="chip" onClick={() => setFilter(f.id)}>
                {f.label}
              </button>
            ))}
          </div>
        </div>
        <ul class="tiles recent-list">
          {rows.map((r) => {
            const seen = p.pictures.get(r.token);
            const why = seen?.state === "none" ? seen.why : null;
            return (
              <Tile
                key={r.token}
                kind={r.kind}
                name={plainName(r.name)}
                title={r.name}
                small={
                  <>
                    <span class="sr-only">{`${KIND_NAME[r.kind]}, edited `}</span>
                    {ago(r.modified, p.now)}
                  </>
                }
                picture={
                  <>
                    {art(<Picture of={seen?.state === "shown" ? seen.picture : BLANK[r.kind]} />)}
                    {why && <span class="tile-why">{WHY[why]}</span>}
                  </>
                }
                onPress={() => p.onOpen(r)}
              />
            );
          })}
        </ul>
        <p class="recent-empty" hidden={rows.length > 0}>
          {p.recent === null ? "Looking for your files…" : filter === "all" ? "Nothing here yet. Make something above." : "No files of this kind yet."}
        </p>
      </section>
    </div>
  );
}
