// The small pictures on Home: a page, a sheet or a slide, drawn as shapes. The
// host makes a file's shapes from the file itself (desktop/apps/office/src/
// preview.rs) and sends no text of it. The templates' shapes are written here,
// after the files in apps/office/data/templates.
import { PALETTE, type Layout, type Theme, LAYOUTS, THEMES } from "../slides/types";
import type { Kind, TemplateId } from "./model";

type DocLook = "title" | "heading" | "text" | "center" | "right" | "item" | "table" | "picture" | "gap";
const DOC_LOOKS: readonly string[] = ["title", "heading", "text", "center", "right", "item", "table", "picture", "gap"];

export type Shapes =
  /** Each row: how it looks, and its width in per cent (a table's: its rows). */
  | { shape: "doc"; rows: [DocLook, number][] }
  /** A letter for each cell: b bold, n a number, t words, anything else empty. */
  | { shape: "grid"; rows: string[] }
  | { shape: "chart"; kind: "bar" | "line" | "pie"; values: number[] }
  | { shape: "slide"; theme: Theme; layout: Layout; title: number; body: number[]; right: number[]; picture: boolean };

/** Why a file has no picture. */
export type Why = "big" | "gone" | "locked" | "broken";
export type Preview = { state: "shown"; picture: Shapes } | { state: "none"; why: Why };

export const WHY: Record<Why, string> = {
  big: "Too big to show",
  gone: "Moved or deleted",
  locked: "Has a password",
  broken: "Can't be shown",
};

const BROKEN: Preview = { state: "none", why: "broken" };

const per = (v: unknown): number => (typeof v === "number" && Number.isFinite(v) ? Math.max(0, Math.min(100, v)) : 0);
const all = (v: unknown, most: number): number[] => (Array.isArray(v) ? v.slice(0, most).map(per) : []);

/** What the host said, held to the shapes this page draws. */
export function asPreview(reply: unknown): Preview {
  const r = reply as { state?: unknown; why?: unknown; picture?: Record<string, unknown> } | null;
  if (r?.state === "none") return typeof r.why === "string" && Object.keys(WHY).includes(r.why) ? { state: "none", why: r.why as Why } : BROKEN;
  const p = r?.state === "shown" ? r.picture : undefined;
  if (p?.shape === "doc" && Array.isArray(p.rows)) {
    const rows = (p.rows as unknown[]).flatMap((x): [DocLook, number][] =>
      Array.isArray(x) && DOC_LOOKS.includes(x[0] as string) ? [[x[0] as DocLook, per(x[1])]] : [],
    );
    return { state: "shown", picture: { shape: "doc", rows: rows.slice(0, 14) } };
  }
  if (p?.shape === "grid" && Array.isArray(p.rows)) {
    const rows = (p.rows as unknown[]).filter((x): x is string => typeof x === "string").map((x) => x.slice(0, 4));
    return { state: "shown", picture: { shape: "grid", rows: rows.slice(0, 8) } };
  }
  if (p?.shape === "chart" && (p.kind === "bar" || p.kind === "line" || p.kind === "pie")) {
    return { state: "shown", picture: { shape: "chart", kind: p.kind, values: all(p.values, 8) } };
  }
  if (p?.shape === "slide" && THEMES.includes(p.theme as Theme) && LAYOUTS.includes(p.layout as Layout)) {
    return {
      state: "shown",
      picture: {
        shape: "slide",
        theme: p.theme as Theme,
        layout: p.layout as Layout,
        title: per(p.title),
        body: all(p.body, 5),
        right: all(p.right, 5),
        picture: p.picture === true,
      },
    };
  }
  return BROKEN;
}

/** An empty file of each kind: a new one, and one whose picture isn't there. */
export const BLANK: Record<Kind, Shapes> = {
  doc: { shape: "doc", rows: [] },
  sheet: { shape: "grid", rows: [] },
  slides: { shape: "slide", theme: "Plain", layout: "Title", title: 0, body: [], right: [], picture: false },
};

export const TEMPLATE_PICTURE: Record<TemplateId, Shapes> = {
  letter: {
    shape: "doc",
    rows: [["right", 24], ["right", 30], ["gap", 0], ["text", 46], ["gap", 0], ["text", 60], ["text", 100], ["text", 96], ["text", 71], ["gap", 0], ["text", 31]],
  },
  cv: {
    shape: "doc",
    rows: [["title", 30], ["text", 81], ["heading", 24], ["text", 100], ["heading", 29], ["text", 34], ["item", 52], ["item", 46], ["heading", 65], ["table", 3]],
  },
  essay: {
    shape: "doc",
    rows: [["title", 32], ["text", 33], ["heading", 35], ["text", 100], ["text", 94], ["heading", 41], ["text", 100], ["text", 99], ["heading", 44], ["text", 39]],
  },
  budget: { shape: "grid", rows: ["bbbb", "tnnn", "tnnn", "tnnn", "bnnn", "....", "bbbb", "tnnn"] },
  invoice: { shape: "grid", rows: ["b...", "tt..", "tt..", "....", "bbbb", "tnnn", "tnnn", "tnnn"] },
  presentation: { shape: "slide", theme: "Pikko", layout: "Title", title: 60, body: [42], right: [], picture: false },
};

const wide = (w: number) => ({ width: `${w}%` });

function Chart({ kind, values }: { kind: "bar" | "line" | "pie"; values: number[] }) {
  if (kind === "bar") {
    return (
      <span class="mini mini-chart">
        {values.map((v) => (
          <i style={{ height: `${Math.max(v, 3)}%` }} />
        ))}
      </span>
    );
  }
  const total = values.reduce((a, b) => a + b, 0) || 1;
  let before = 0;
  return (
    <span class="mini mini-chart">
      <svg viewBox="0 0 100 80">
        {kind === "line" ? (
          <polyline class="line" points={values.map((v, i) => `${values.length > 1 ? (i * 100) / (values.length - 1) : 50},${78 - v * 0.76}`).join(" ")} />
        ) : (
          values.map((v, i) => {
            const part = (v * 100) / total;
            const at = before;
            before += part;
            return <circle class="part" data-part={i % 4} cx="50" cy="40" r="19" pathLength={100} stroke-dasharray={`${part} ${100 - part}`} stroke-dashoffset={-at} />;
          })
        )}
      </svg>
    </span>
  );
}

function Slide({ s }: { s: Extract<Shapes, { shape: "slide" }> }) {
  const c = PALETTE[s.theme];
  const look = { background: c.bg, color: c.ink, "--accent": c.accent } as Record<string, string>;
  const lines = (list: number[]) => (
    <span class="lines">
      {list.map((w) => (
        <i style={wide(w)} />
      ))}
    </span>
  );
  return (
    <span class="mini mini-slide" data-layout={s.layout} style={look}>
      {s.title > 0 && <b style={wide(s.title)} />}
      {s.layout === "Title" && lines(s.body.slice(0, 1))}
      {s.layout === "TitleBody" && lines(s.body)}
      {s.layout === "TwoColumn" && (
        <span class="columns">
          {lines(s.body)}
          {lines(s.right)}
        </span>
      )}
      {s.layout === "Picture" && s.picture && <span class="box" />}
    </span>
  );
}

/** The picture itself. What it stands for is said in words beside it. */
export function Picture({ of: s }: { of: Shapes }) {
  if (s.shape === "chart") return <Chart kind={s.kind} values={s.values} />;
  if (s.shape === "slide") return <Slide s={s} />;
  if (s.shape === "doc") {
    return (
      <span class="mini mini-doc">
        {s.rows.map(([look, w]) => {
          if (look !== "table") return <i class={look} style={look === "gap" ? undefined : wide(w)} />;
          return (
            <span class="table">
              {Array.from({ length: Math.max(1, Math.min(4, w)) }, () => (
                <i />
              ))}
            </span>
          );
        })}
      </span>
    );
  }
  if (s.rows.length === 0) {
    return (
      <span class="mini mini-grid empty">
        {Array.from({ length: 28 }, () => (
          <i />
        ))}
      </span>
    );
  }
  return (
    <span class="mini mini-grid">
      {s.rows.flatMap((r) => Array.from({ length: 4 }, (_, c) => <i data-cell={"bnt".includes(r[c] ?? ".") ? r[c] : undefined} />))}
    </span>
  );
}
