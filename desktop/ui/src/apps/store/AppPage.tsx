// One app's page: its icon, name and one line with Save and the one blue
// button beside them; the facts its source gives (one it doesn't give isn't
// shown); its pictures and its own words; what it may do, the strongest first;
// and where to get it (a choice when the app is in several sources). The
// question itself appears on the dock, never here.
import { useEffect, useRef, useState } from "preact/hooks";
import { appCall } from "@plutos/app/appbridge";
import { Button } from "@plutos/app/components/Button";
import { RemoveButton } from "./Library";
import { AppButton, averageText, Blocks, Failed, Icon, Quiet, RATED_BY, ratingsText, Rows, Section, Waiting } from "./parts";
import { useStore } from "./state";
import { dateText, type DetailView, type EntryView, type Loaded, type PageView, type PictureView, plainVersion, type Rating, type RowView, type Source, sourceKey, words } from "./types";

/** This many blocks of an app's own words, then "Show more". */
const SHORT = 3;

/** Where to get it: one row a source, a radio group (one tab stop, arrows move
    the choice), the chosen row on the chosen fill. */
function Sources({ all, chosen, onPick }: { all: EntryView[]; chosen: EntryView; onPick(e: EntryView): void }) {
  const refs = useRef<(HTMLButtonElement | null)[]>([]);
  const current = all.findIndex((e) => e.source === chosen.source);

  const pick = (i: number, focus: boolean) => {
    const e = all[i];
    if (!e) return;
    if (focus) refs.current[i]?.focus();
    if (e.source !== chosen.source) onPick(e);
  };
  const onKeyDown = (ev: KeyboardEvent, i: number) => {
    const n = all.length;
    let next: number | null = null;
    if (ev.key === "ArrowDown" || ev.key === "ArrowRight") next = (i + 1) % n;
    else if (ev.key === "ArrowUp" || ev.key === "ArrowLeft") next = (i - 1 + n) % n;
    else if (ev.key === "Home") next = 0;
    else if (ev.key === "End") next = n - 1;
    if (next !== null) {
      ev.preventDefault();
      pick(next, true);
    }
  };

  return (
    <div class="lines sources" role="radiogroup" aria-label="Where to get it">
      {all.map((e, i) => {
        const checked = i === current;
        return (
          <button
            key={e.source}
            type="button"
            role="radio"
            class="line source-line"
            data-part="source"
            ref={(el) => {
              refs.current[i] = el;
            }}
            aria-checked={checked ? "true" : "false"}
            tabIndex={checked || (current < 0 && i === 0) ? 0 : -1}
            onClick={() => pick(i, false)}
            onKeyDown={(ev) => onKeyDown(ev, i)}
          >
            <span class="line-words">{e.source_label}</span>
            <span class="line-answer">
              {e.size_text !== "" ? <span>{e.size_text}</span> : null}
              {e.verified ? <span class="verified">Verified publisher</span> : null}
            </span>
          </button>
        );
      })}
    </div>
  );
}

/** Asks again whenever the app changes (or `again` is called); a late answer
 * about another is dropped. */
function useAnswer<T>(key: string, ask: (() => Promise<unknown>) | null): [Loaded<T>, () => void] {
  const [got, setGot] = useState<{ key: string; value: Loaded<T> }>({ key, value: null });
  const [tries, setTries] = useState(0);
  useEffect(() => {
    let live = true;
    setGot({ key, value: null });
    ask?.().then(
      (v) => {
        if (live) setGot({ key, value: { ok: v as T } });
      },
      (e: unknown) => {
        if (live) setGot({ key, value: { error: words(e) } });
      },
    );
    return () => {
      live = false;
    };
  }, [key, tries]);
  return [got.key === key ? got.value : null, () => setTries((n) => n + 1)];
}

const ok = <T,>(l: Loaded<T>): T | null => (l && "ok" in l ? l.ok : null);

function Pictures({ entry, count }: { entry: EntryView; count: number }) {
  const args = { source: entry.source as Source, id: entry.id };
  const [got] = useAnswer<{ pictures: PictureView[] }>(sourceKey(args.source, args.id), () => appCall({ call: "store_pictures", args }));
  const pictures = ok(got)?.pictures ?? [];
  // None could be fetched: no empty frames, and nothing to say.
  if (count === 0 || (got !== null && pictures.length === 0)) return null;
  return (
    <Section title="Pictures">
      {got === null ? (
        <Quiet>Getting the pictures…</Quiet>
      ) : (
        <ul class="shots">
          {pictures.map((p, i) => (
            <li key={p.src}>
              <img src={p.src} width={p.width} height={p.height} alt={p.caption || `Picture ${i + 1} of ${entry.name}`} />
            </li>
          ))}
        </ul>
      )}
    </Section>
  );
}

function About({ page }: { page: PageView }) {
  const [all, setAll] = useState(false);
  const more = page.description.length > SHORT;
  return (
    <Section title="About">
      <Blocks blocks={all ? page.description : page.description.slice(0, SHORT)} />
      {more ? (
        <button type="button" class="link" aria-expanded={all ? "true" : "false"} data-pap-key="store.about_more" onClick={() => setAll(!all)}>
          {all ? "Show less" : "Show more"}
        </button>
      ) : null}
    </Section>
  );
}

function WhatsNew({ page }: { page: PageView }) {
  const [all, setAll] = useState(false);
  return (
    <Section title="What's new">
      {(all ? page.releases : page.releases.slice(0, 1)).map((r, i) => (
        <div key={i} class="release">
          <p class="release-head">
            Version {plainVersion(r.version)}
            {r.date_unix !== null ? `, ${dateText(r.date_unix)}` : ""}
          </p>
          <Blocks blocks={r.notes} />
        </div>
      ))}
      {page.releases.length > 1 ? (
        <button type="button" class="link" aria-expanded={all ? "true" : "false"} data-pap-key="store.older" onClick={() => setAll(!all)}>
          {all ? "Hide older versions" : "Older versions"}
        </button>
      ) : null}
    </Section>
  );
}

function CanDo({ detail, installed }: { detail: DetailView; installed: boolean }) {
  const answers = detail.answers ?? [];
  return (
    <>
      <ul class="lines perms" aria-label="What it can do">
        {answers.map((a) => (
          <li key={a.what} class="line perm" data-level={a.level}>
            <span>{a.what}</span>
            <span class="line-answer">{a.answer}</span>
          </li>
        ))}
        {answers.length === 0 && detail.permissions.length === 0 ? <li class="line perm quiet-line">Nothing special.</li> : null}
        {answers.length === 0
          ? detail.permissions.map((p) => (
              <li key={p.words} class="line perm" data-level={p.level}>
                {p.words}
              </li>
            ))
          : null}
      </ul>
      {detail.needs_snap_service && !installed ? (
        <p class="snapd" data-part="snapd">
          First this installs the Snap service
        </p>
      ) : null}
    </>
  );
}

function AlsoLike({ word, not }: { word: string; not: string }) {
  const { lists, loadList, here } = useStore();
  useEffect(() => loadList(word), [word]);
  const apps = (ok(lists[word] ?? null)?.apps ?? []).filter((a) => sourceKey(a.source, a.id) !== not && !here.has(sourceKey(a.source, a.id)));
  return apps.length > 0 ? (
    <Section title="You might also like">
      <Rows label="You might also like" apps={apps.slice(0, 3)} />
    </Section>
  ) : null;
}

export function AppPage({ entry, row, onSource }: { entry: EntryView; row: RowView | null; onSource(e: EntryView): void }) {
  const store = useStore();
  const args = { source: entry.source as Source, id: entry.id };
  const key = sourceKey(entry.source, entry.id);
  const [about, askAbout] = useAnswer<PageView>(key, () => appCall({ call: "store_page", args }));
  const [plan, askPlan] = useAnswer<DetailView>(key, () => appCall({ call: "store_detail", args }));
  // Asked for on its own: the page doesn't wait for it, and without an answer
  // there is just no rating. Only Flathub's apps can have one.
  const [stars] = useAnswer<{ rating: Rating | null }>(key, entry.source === "flatpak" ? () => appCall({ call: "store_rating", args }) : null);
  // One Try again asks every answer that failed again. The button goes away
  // as it is pressed, so the focus moves to the heading first.
  const doHeading = useRef<HTMLHeadingElement>(null);
  const again = (): void => {
    doHeading.current?.focus();
    if (about && "error" in about) askAbout();
    if (plan && "error" in plan) askPlan();
  };
  const rating = ok(stars)?.rating ?? null;
  const page = ok(about);
  const detail = ok(plan);
  const shown = page ?? entry;
  const name = page?.name ?? detail?.name ?? entry.name;
  const installed = store.here.has(key);
  const saved = store.saved.has(key);
  const all = row ? [row.default, ...row.others] : [entry];

  const internet = detail?.answers?.find((a) => a.what === "Use the internet")?.answer;
  const facts: [string, string][] = [];
  if (rating) facts.push([averageText(rating), `out of 5, ${ratingsText(rating)}`]);
  if (page && page.version !== "") facts.push([plainVersion(page.version), "version"]);
  if (page?.updated_unix) facts.push([dateText(page.updated_unix), "last update"]);
  const size = detail?.download_text || shown.size_text;
  if (size) facts.push([size, "download"]);
  if (internet) facts.push([internet, "uses the internet"]);

  return (
    <article class="detail" aria-label={name}>
      <header class="detail-head">
        <Icon src={shown.icon} big />
        <div class="detail-title">
          <h1 tabIndex={-1} data-part="name" dir="auto">
            {name}
          </h1>
          {shown.summary !== "" ? (
            <p class="detail-sum" dir="auto">
              {shown.summary}
            </p>
          ) : null}
          {shown.verified ? (
            <p class="detail-by">
              <span class="verified">Verified publisher{page?.publisher ? `, ${page.publisher}` : ""}</span>
            </p>
          ) : page?.publisher ? (
            <p class="detail-by">By {page.publisher}</p>
          ) : null}
        </div>
        <div class="actions">
          {installed ? (
            <RemoveButton entry={{ ...entry, name }} />
          ) : (
            <Button aria-label={saved ? `Saved. Take ${name} out of Saved for later` : `Save ${name} for later`} data-pap-key="store.save" onClick={() => store.save(entry, !saved)}>
              {saved ? "Saved" : "Save"}
            </Button>
          )}
          <AppButton entry={{ ...entry, name }} primary busy={detail === null} />
        </div>
      </header>
      <Waiting id={key} />

      {facts.length > 0 ? (
        <dl class="facts">
          {facts.map(([value, what]) => (
            <div key={what}>
              <dt>{what}</dt>
              <dd>{value}</dd>
            </div>
          ))}
        </dl>
      ) : null}
      {rating ? <p class="hint rated-by">{RATED_BY}</p> : null}

      {page && page.picture_count > 0 ? <Pictures key={`shots:${key}`} entry={entry} count={page.picture_count} /> : null}

      <div class="halves">
        <div key="words">
          {about === null ? <Quiet>Getting the details…</Quiet> : null}
          {about && "error" in about ? (
            <p class="error" role="alert">
              {about.error}
            </p>
          ) : null}
          {page && page.description.length > 0 ? <About key={`about:${key}`} page={page} /> : null}
          {page && page.releases.length > 0 ? <WhatsNew key={`new:${key}`} page={page} /> : null}
          {page && page.description.length === 0 && page.releases.length === 0 ? (
            <Section title="About">
              <p class="empty">{entry.source === "flatpak" ? "Its makers haven't written about it." : `${entry.source_label} has nothing more about it here.`}</p>
            </Section>
          ) : null}
        </div>
        <div key="facts">
          <Section title="What it can do" headingRef={doHeading}>
            {plan === null ? <Quiet>Checking what it can do…</Quiet> : null}
            {/* Said once when neither answer came. */}
            {plan && "error" in plan && !(about && "error" in about && about.error === plan.error) ? <Failed text={plan.error} again={again} /> : null}
            {plan && "error" in plan && about && "error" in about && about.error === plan.error ? (
              <div class="failed">
                <p class="empty">Not known right now.</p>
                <Button data-pap-key="store.again" onClick={again}>
                  Try again
                </Button>
              </div>
            ) : null}
            {detail ? <CanDo detail={detail} installed={installed} /> : null}
          </Section>
          <Section title="Where to get it">
            <Sources all={all} chosen={entry} onPick={onSource} />
            {detail?.installed_text || page?.license ? (
              <ul class="lines" aria-label="More about it">
                {detail?.installed_text ? (
                  <li class="line">
                    <span>Takes up</span>
                    <span class="line-answer">{detail.installed_text}</span>
                  </li>
                ) : null}
                {page?.license ? (
                  <li class="line">
                    <span>Licence</span>
                    <span class="line-answer">{page.license}</span>
                  </li>
                ) : null}
              </ul>
            ) : null}
          </Section>
        </div>
      </div>
      {page?.category ? <AlsoLike word={page.category} not={key} /> : null}
    </article>
  );
}
