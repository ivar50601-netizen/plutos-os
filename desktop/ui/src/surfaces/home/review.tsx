// Agent mode's Review card:
// what a job changed while the person was away, one line per change, with
// Open, Undo, Undo all and Accept all, and a panel that shows one change
// (created, moved, trashed). The thread keeps only the run's id; the lines
// are read from agentd (`review_open`) each time the card appears or the
// run reports more, so a card survives a restart because the journal is on
// disk. Every name here is the person's own file or agentd's word, shown as
// a text node. Nothing is a path: folders arrive as home-relative names.
import { useEffect, useRef, useState } from "preact/hooks";
import { call } from "../../lib/bridge";
import { Button } from "../../lib/components/Button";
import type { HomeConflict } from "../../gen/HomeConflict";
import type { HomeReview } from "../../gen/HomeReview";
import type { HomeReviewLine } from "../../gen/HomeReviewLine";
import { changeCount, dirWords, diffable, lineWords, reviewTitle, sizeWords, whenWords } from "./model";

const UNDO_DAYS = 30;

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/** The mark in a line's tile: a glyph and, for a screen reader, the word. */
const MARK: Record<string, { cls: string; glyph: string }> = {
  created: { cls: "nw", glyph: "+" },
  edited: { cls: "ed", glyph: "±" },
  moved: { cls: "mv", glyph: "→" },
  trashed: { cls: "tr", glyph: "−" },
  ran: { cls: "rn", glyph: "›_" },
  screen: { cls: "sc", glyph: "◎" },
  drafted: { cls: "ed", glyph: "✎" },
  scheduled: { cls: "sc", glyph: "◷" },
};

type Props = { run: string; name: string; rev: number };

export function ReviewCard({ run, name, rev }: Props) {
  const [view, setView] = useState<HomeReview | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [confirmAll, setConfirmAll] = useState(false);
  const [opened, setOpened] = useState<string | null>(null);
  const latest = useRef(0);
  const back = useRef<string | null>(null);

  async function request(body: Parameters<typeof call>[0], what: string | null) {
    const n = ++latest.current;
    if (what) setBusy(what);
    try {
      const r = (await call(body)) as HomeReview;
      if (n === latest.current) {
        setView(r);
        setError(null);
      }
    } catch (e) {
      if (n === latest.current) setError(message(e));
    } finally {
      if (n === latest.current) setBusy(null);
    }
  }

  const load = () => request({ call: "review_open", args: { run } }, null);
  useEffect(() => {
    void load();
  }, [run, rev]);

  // Back from a change's panel, focus goes where it came from.
  useEffect(() => {
    if (opened === null && back.current) {
      const id = back.current;
      back.current = null;
      document.querySelector<HTMLElement>(`[data-open="${id}"]`)?.focus();
    }
  }, [opened]);

  const undo = (line: string | null, extra: { confirm?: boolean; choice?: HomeConflict } = {}) =>
    request(
      { call: "review_undo", args: { run, line, confirm: extra.confirm ?? false, choice: extra.choice ?? null } },
      line ?? "all",
    );
  const accept = () => request({ call: "review_accept", args: { run } }, "accept");

  if (!view) {
    return (
      <section class="card review" aria-label={`Changes from ${name}`}>
        {error ? (
          <>
            <p class="quiet" role="alert" dir="auto">{error}</p>
            <div class="actions">
              <Button onClick={() => void load()}>Try again</Button>
            </div>
          </>
        ) : (
          <p class="quiet">Looking at what changed…</p>
        )}
      </section>
    );
  }

  const open = view.state === "open";
  const lines = view.lines;
  const label = view.label || name;
  const n = changeCount(lines);
  const at = opened ? lines.findIndex((l) => l.id === opened) : -1;

  if (at >= 0) {
    const l = lines[at]!;
    const shown = lines.filter(diffable);
    const pos = shown.findIndex((x) => x.id === l.id);
    const next = shown[pos + 1];
    const close = () => {
      back.current = l.id;
      setOpened(null);
    };
    return (
      <section class="card review panel" aria-label={`Change ${pos + 1} of ${shown.length}: ${l.label}`}>
        <div class="rb">
          <button type="button" class="back" onClick={close}>‹ Review</button>
          <b dir="auto">{l.label}</b>
          <span class="of">Change {pos + 1} of {shown.length}</span>
          <span class="sp" />
          {l.state === "kept" && (
            <Button class="small ghost-on-dark" busy={busy === l.id} onClick={() => void undo(l.id)}>Undo this</Button>
          )}
          <Button
            class="small light"
            onClick={() => {
              if (next) setOpened(next.id);
              else close();
            }}
          >
            Keep, next
          </Button>
        </div>
        <Diff line={l} until={view.keep_until_unix} />
        {view.ask && view.ask.line === l.id && <Ask view={view} busy={busy} onYes={() => void undo(l.id, { confirm: true })} onNo={() => void load()} />}
        {view.notice && <p class="quiet" role="status">{view.notice}</p>}
        {error && <p class="problem" role="alert">{error}</p>}
      </section>
    );
  }

  return (
    <section class="card review" aria-label={`Changes from ${name}`}>
      <p class="top">
        <span class={`chip ${open ? "rev" : "plain"}`}>{open ? "Review" : "Reviewed"}</span>
        <span class="sub" dir="auto">{label}</span>
      </p>
      <h2>{reviewTitle(view.state, n)}</h2>
      {view.damaged && (
        <p class="quiet" role="status">Part of this list couldn't be read, so a change may be missing from it.</p>
      )}
      <ul class="chg" aria-label="Changes">
        {lines.map((l) => (
          <Line
            key={l.id}
            l={l}
            busy={busy === l.id}
            onOpen={() => {
              back.current = l.id;
              setOpened(l.id);
            }}
            onUndo={() => void undo(l.id)}
            onChoice={(c) => void undo(l.id, { choice: c })}
          />
        ))}
      </ul>
      {view.ask && (
        <Ask
          view={view}
          busy={busy}
          onYes={() => void undo(view.ask!.line, { confirm: true })}
          onNo={() => void load()}
        />
      )}
      {open && !confirmAll && (
        <div class="actions">
          <Button primary busy={busy === "accept"} onClick={() => void accept()}>Accept all</Button>
          <Button busy={busy === "all"} onClick={() => setConfirmAll(true)}>Undo all</Button>
        </div>
      )}
      {open && confirmAll && (
        <div class="ask" role="group" aria-label="Put everything back?">
          <p>Put back {n === 1 ? "this change" : `all ${n} changes`}? Anything you changed in these files since will be set aside, not lost.</p>
          <div class="actions">
            <Button
              primary
              busy={busy === "all"}
              onClick={() => {
                setConfirmAll(false);
                void undo(null);
              }}
            >
              Yes, put {n === 1 ? "it" : "them"} back
            </Button>
            <Button onClick={() => setConfirmAll(false)}>Keep {n === 1 ? "it" : "them"}</Button>
          </div>
        </div>
      )}
      {!open && <p class="quiet">{closing(view)}</p>}
      {view.notice && <p class="quiet" role="status">{view.notice}</p>}
      {error && <p class="problem" role="alert">{error}</p>}
    </section>
  );
}

/** What the card says once it is no longer waiting for an answer. */
function closing(v: HomeReview): string {
  switch (v.state) {
    case "accepted":
      return v.keep_until_unix
        ? `Accepted. Undo still works until ${whenWords(v.keep_until_unix)}.`
        : `Accepted. Undo still works for ${UNDO_DAYS} days.`;
    case "partly_undone":
      return "Some changes were put back. The rest stay, and each one still has its Undo.";
    case "all_undone":
      return "Everything was put back.";
    case "closed_kept":
      return "You didn't answer for 60 days, so these changes stay as they are.";
    default:
      return "";
  }
}

function Ask({ view, busy, onYes, onNo }: { view: HomeReview; busy: string | null; onYes(): void; onNo(): void }) {
  const also = view.ask?.also ?? 0;
  return (
    <div class="ask" role="group" aria-label="Put back later changes too?">
      <p>
        This also puts back {also} later {also === 1 ? "change" : "changes"} to the same place, so they don't end up
        pointing at nothing.
      </p>
      <div class="actions">
        <Button primary busy={busy !== null} onClick={onYes}>Put {also === 1 ? "it" : "them"} back too</Button>
        <Button onClick={onNo}>Never mind</Button>
      </div>
    </div>
  );
}

function Line(p: {
  l: HomeReviewLine;
  busy: boolean;
  onOpen(): void;
  onUndo(): void;
  onChoice(c: HomeConflict): void;
}) {
  const { l } = p;
  const mark = MARK[l.what] ?? MARK.edited!;
  const words = lineWords(l);
  const undone = l.state === "undone";
  return (
    <li class={`ch ${l.state}`}>
      <span class={`k ${mark.cls}`} aria-hidden="true">{mark.glyph}</span>
      <div class="what">
        <p dir="auto">
          {words.verb} <b>{l.label}</b>
          {words.rest}
        </p>
        <small dir="auto">{l.state === "kept" ? words.note : l.summary_line || words.note}</small>
        {l.state === "conflict" && (
          <span class="choices">
            <Button class="small" onClick={() => p.onChoice("keep_mine")} aria-label={`Keep mine: ${l.label}`}>Keep mine</Button>
            <Button class="small" onClick={() => p.onChoice("put_original_back")} aria-label={`Put the original back: ${l.label}`}>
              Put the original back
            </Button>
          </span>
        )}
      </div>
      <span class="ends">
        {diffable(l) && (
          <button type="button" class="ul" data-open={l.id} aria-label={`Open ${l.label}`} onClick={p.onOpen}>Open</button>
        )}
        {(l.state === "kept" || l.state === "failed_to_undo") && (
          <button
            type="button"
            class="ul"
            aria-label={`${l.state === "failed_to_undo" ? "Try to undo" : "Undo"} ${l.label}`}
            aria-disabled={p.busy ? "true" : undefined}
            onClick={() => !p.busy && p.onUndo()}
          >
            {l.state === "failed_to_undo" ? "Try again" : "Undo"}
          </button>
        )}
        {undone && <span class="done">Put back</span>}
      </span>
    </li>
  );
}

/** One change, as the panel shows it. */
function Diff({ line: l, until }: { line: HomeReviewLine; until: number | null }) {
  const size = sizeWords(l.size_kb);
  const from = dirWords(l.from_dir);
  const to = dirWords(l.to_dir);
  const preview = l.preview ? l.preview.split("\n") : [];
  if (l.what === "moved") {
    const rename = l.from_dir === l.to_dir;
    const was = rename ? l.summary_line.replace(/^Renamed from /, "") : l.label;
    return (
      <div class="diff" role="group" aria-label={rename ? "Renamed" : "Moved"}>
        <p class="pair out" aria-label="Taken out">
          <span class="gut" aria-hidden="true">−</span>
          <span class="tag">Before</span>
          <span dir="auto">{rename ? was : `${from} › ${l.label}`}</span>
        </p>
        <p class="pair in" aria-label="Added">
          <span class="gut" aria-hidden="true">+</span>
          <span class="tag">After</span>
          <span dir="auto">{rename ? l.label : `${to} › ${l.label}`}</span>
        </p>
        {size && <p class="quiet">{size}</p>}
      </div>
    );
  }
  if (l.what === "trashed") {
    return (
      <div class="diff" role="group" aria-label="Moved to the undo area">
        <dl>
          <dt>Name</dt>
          <dd dir="auto">{l.label}</dd>
          <dt>Folder</dt>
          <dd dir="auto">{from}</dd>
          {size && (
            <>
              <dt>Size</dt>
              <dd>{size}</dd>
            </>
          )}
        </dl>
        {preview.length > 0 && <Preview lines={preview} mark="−" label="Taken out" />}
        <p class="quiet">
          Moved to the undo area. Back in {UNDO_DAYS} days: {whenWords(until ?? Math.floor(Date.now() / 1000) + UNDO_DAYS * 86400)}
        </p>
      </div>
    );
  }
  return (
    <div class="diff" role="group" aria-label="Created">
      <dl>
        <dt>Name</dt>
        <dd dir="auto">{l.label}</dd>
        <dt>Folder</dt>
        <dd dir="auto">{to}</dd>
        {size && (
          <>
            <dt>Size</dt>
            <dd>{size}</dd>
          </>
        )}
      </dl>
      {preview.length > 0 ? <Preview lines={preview} mark="+" label="Added" /> : <p class="quiet">{l.summary_line}</p>}
    </div>
  );
}

function Preview({ lines, mark, label }: { lines: string[]; mark: string; label: string }) {
  return (
    <ul class={`lines ${mark === "+" ? "in" : "out"}`} aria-label={label}>
      {lines.map((t, n) => (
        <li key={n}>
          <span class="gut" aria-hidden="true">{mark}</span>
          <span dir="auto">{t}</span>
        </li>
      ))}
    </ul>
  );
}
