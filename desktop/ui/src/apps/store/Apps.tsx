// Games and Apps: the kinds of apps as coloured tiles, and Flathub's lists in
// Flathub's order, the first few with a picture as cards. "Websites" and "Made for you" are kinds of apps too.
import { useEffect } from "preact/hooks";
import { LineIcon, type LineIconName } from "../../lib/LineIcon";
import { useStore } from "./state";
import { Card, Failed, News, Notes, Quiet, Rows, Section } from "./parts";
import { type View, sourceKey } from "./types";

const TITLE = "Popular on Flathub";

const KINDS: { key: string; label: string; icon: LineIconName; view?: View }[] = [
  { key: "graphics", label: "Create", icon: "picture" },
  { key: "office", label: "Work", icon: "page" },
  { key: "audiovideo", label: "Listen and watch", icon: "music" },
  { key: "education", label: "Learn", icon: "book" },
  { key: "network", label: "Internet", icon: "globe" },
  { key: "development", label: "Build software", icon: "code" },
  { key: "healthfitness", label: "Health", icon: "heart" },
  { key: "science", label: "Science", icon: "flask" },
  { key: "utility", label: "Tools", icon: "sliders" },
  { key: "system", label: "Look after your computer", icon: "screen" },
  { key: "websites", label: "Websites", icon: "link", view: { kind: "websites" } },
  { key: "made", label: "Made for you", icon: "bolt", view: { kind: "made" } },
];

/** The tiles take these in turn. Seven, for at most six tiles in a row
    (store.css): no row has one twice, and no tile touches its own colour. */
const TONES = ["brand", "teal", "purple", "navy", "magenta", "indigo", "slate"];

/** One of Flathub's lists. */
export function List({ word, label }: { word: string; label: string }) {
  const { ready, lists, loadList } = useStore();
  useEffect(() => {
    if (ready) loadList(word);
  }, [ready, word]);
  const list = lists[word] ?? null;
  if (list === null) return ready ? <Quiet>Getting the list…</Quiet> : null;
  if ("error" in list) return <Failed text={list.error} again={() => loadList(word, true)} />;
  return (
    <>
      <Notes old={list.ok.old_line} />
      {list.ok.apps.length > 0 ? <Rows label={label} apps={list.ok.apps} /> : <p class="empty">Nothing here yet.</p>}
    </>
  );
}

/** The most installed: a few as pictures, the others as rows. With `lead` the
    pictures open the page, one of them large, and it is the rows' heading. */
function Popular({ word, label, lead }: { word: string; label: string; lead?: string }) {
  const { ready, lists, loadList } = useStore();
  useEffect(() => {
    if (ready) loadList(word);
  }, [ready, word]);
  const list = lists[word] ?? null;
  const cards = list && "ok" in list ? list.ok.cards : [];
  if (list === null || "error" in list || cards.length === 0) {
    const apps = list && "ok" in list ? list.ok.apps : [];
    return (
      <>
        <News events={list && "ok" in list ? list.ok.news : []} also={new Set(apps.map((a) => sourceKey(a.source, a.id)))} />
        <Section title={TITLE}>
          <List word={word} label={label} />
        </Section>
      </>
    );
  }
  const shown = new Set(cards.map((c) => sourceKey(c.source, c.id)));
  const rest = list.ok.apps.filter((a) => !shown.has(sourceKey(a.source, a.id)));
  const pictures = cards.map((c, i) => <Card key={sourceKey(c.source, c.id)} card={c} label={lead ? TITLE : undefined} big={lead !== undefined && i === 0} />);
  const news = <News events={list.ok.news} also={new Set(rest.map((a) => sourceKey(a.source, a.id)))} />;
  const rows = rest.length > 0 ? <Rows label={label} apps={rest} /> : null;
  if (!lead) {
    return (
      <>
        {news}
        <Section title={TITLE}>
          <Notes old={list.ok.old_line} />
          <div class="cards">{pictures}</div>
          {rows}
        </Section>
      </>
    );
  }
  return (
    <>
      <Notes old={list.ok.old_line} />
      <div class={cards.length > 1 ? "hero" : "hero alone"}>{pictures}</div>
      {news}
      {rows ? <Section title={lead}>{rows}</Section> : null}
    </>
  );
}

export const Games = () => (
  <>
    <h1 tabIndex={-1}>Games</h1>
    <Popular word="game" label="Popular games" lead="More popular games" />
  </>
);

export function Apps() {
  const { go } = useStore();
  return (
    <>
      <h1 tabIndex={-1}>Apps</h1>
      <ul class="tiles" aria-label="Kinds of apps">
        {KINDS.map(({ key, label, icon, view }, i) => (
          <li key={key}>
            <button
              type="button"
              class="tile"
              data-tone={TONES[i % TONES.length]}
              data-open={`tile.${key}`}
              data-pap-key={`store.kind.${key}`}
              onClick={() => go(view ?? { kind: "list", word: key, label })}
            >
              <LineIcon name={icon} size={20} />
              <span>{label}</span>
            </button>
          </li>
        ))}
      </ul>
      <Popular word="popular" label="Popular apps" />
    </>
  );
}
