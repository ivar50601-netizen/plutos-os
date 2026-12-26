// Charts: bar, line and pie, drawn as SVG from the numbers the module worked
// out, at the size they have on the sheet. A chart's title and labels are
// shown as text. The charts themselves sit on the grid (ChartLayer.tsx); this
// panel lists them, finds one on the sheet, and makes new ones from A1 ranges
// the person types (the module checks them).
import { useMemo, useState } from "preact/hooks";
import { spotName, spotOf } from "./spot";
import type { ChartData } from "./types";

const PALETTE = ["#8ccbea", "#c98e62", "#debea5", "#8E3B22", "#6B8FA8", "#f2e27a"];
/** Room at the sides, and for a line of words above and under the bars. */
const SIDE = 8;
const LINE = 18;
/** With more bars than this they are drawn as one shape, with no words. */
const MANY = 200;
/** About how wide a character is, at the usual text size. */
const CHAR = 7;

const nums = (v: (number | null)[]): number[] => v.map((n) => (typeof n === "number" && Number.isFinite(n) ? n : 0));
const number = (n: number): string => n.toLocaleString("en", { maximumFractionDigits: 2 });
export const textScale = (): number => Number.parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--text-scale")) || 1;

/** Whether there is any number to draw. */
export const hasNumbers = (c: ChartData): boolean => (c.series[0]?.values ?? []).some((v) => typeof v === "number" && Number.isFinite(v));

/** What the chart says, in words: its first numbers. */
export function inWords(c: ChartData): string {
  const s = c.series[0];
  if (!s || !hasNumbers(c)) return "no numbers";
  const said = s.values.slice(0, 12).map((v, i) => `${s.labels[i] || i + 1}: ${v === null ? "empty" : number(v)}`);
  return said.join(", ") + (s.values.length > 12 ? `, and ${s.values.length - 12} more` : "");
}

/** Where a number goes, from `bottom` up to `top`: from the lowest number (never above zero)
 * to the highest (never below zero). With nothing below zero the highest is at least 1, as it
 * always was, and zero is at the bottom. */
function scaleOf(values: number[], top: number, bottom: number) {
  const lo = values.reduce((a, b) => Math.min(a, b), 0);
  const hi = lo === 0 ? values.reduce((a, b) => Math.max(a, b), 1) : values.reduce((a, b) => Math.max(a, b), 0);
  const room = Math.max(1, bottom - top);
  const y = (v: number) => bottom - ((v - lo) / (hi - lo)) * room;
  return { y, zero: y(0), negative: lo < 0 };
}

/** The line at zero, drawn when a number is below it. */
function ZeroLine({ y, w }: { y: number; w: number }) {
  return <line data-part="zero" x1={SIDE} x2={w - SIDE} y1={y} y2={y} stroke="currentColor" stroke-opacity="0.5" stroke-width="1" />;
}

interface Box {
  c: ChartData;
  w: number;
  h: number;
}

/** The words under the bars or points: every one, or as many as have room. */
function Labels({ c, at, step, y, char }: { c: ChartData; at(i: number): number; step: number; y: number; char: number }) {
  const labels = c.series[0]?.labels ?? [];
  if (labels.length === 0 || labels.length > MANY) return null;
  // At least four letters have room, else some are left out.
  const each = Math.max(1, Math.ceil((char * 5) / step));
  const room = Math.floor((step * each) / char) - 1;
  return (
    <g>
      {labels.map((l, i) =>
        i % each === 0 && l !== "" ? (
          <text key={i} x={at(i)} y={y} text-anchor="middle">
            {l.length > room ? `${l.slice(0, Math.max(1, room - 1))}…` : l}
          </text>
        ) : null,
      )}
    </g>
  );
}

function Bars({ c, w, h }: Box) {
  const values = nums(c.series[0]?.values ?? []);
  const scale = textScale();
  const char = CHAR * scale;
  const line = LINE * scale;
  const step = (w - SIDE * 2) / Math.max(1, values.length);
  const floor = h - line;
  // A number below zero has a line of room under its bar for its words.
  const below = values.some((v) => v < 0);
  const { y, zero, negative } = scaleOf(values, line, below ? floor - line : floor);
  const wide = Math.max(1, step * 0.62);
  const x = (i: number) => SIDE + i * step + (step - wide) / 2;
  if (values.length > MANY) {
    return (
      <g>
        <path fill={PALETTE[0]} d={values.map((v, i) => `M${x(i)},${zero}V${y(v)}h${wide}V${zero}z`).join("")} />
        {negative && <ZeroLine y={zero} w={w} />}
      </g>
    );
  }
  const said = values.map(number);
  const fits = said.every((s) => s.length * char <= step);
  return (
    <g>
      {values.map((v, i) => (
        <g key={i}>
          <rect class="chart-shape" x={x(i)} y={Math.min(y(v), zero)} width={wide} height={Math.abs(zero - y(v))} rx={Math.min(3, wide / 4)} fill={PALETTE[0]}>
            <title>{`${c.series[0]?.labels[i] || i + 1}: ${v}`}</title>
          </rect>
          {fits && c.series[0]?.values[i] !== null && (
            <text x={x(i) + wide / 2} y={v < 0 ? y(v) + line - 5 : y(v) - 5} text-anchor="middle">
              {said[i]}
            </text>
          )}
        </g>
      ))}
      {negative && <ZeroLine y={zero} w={w} />}
      <Labels c={c} at={(i) => x(i) + wide / 2} step={step} y={h - 4} char={char} />
    </g>
  );
}

function Line({ c, w, h }: Box) {
  const values = nums(c.series[0]?.values ?? []);
  const scale = textScale();
  const line = LINE * scale;
  // The first and last words need half their width at the sides.
  const side = SIDE + 16 * scale;
  const step = (w - side * 2) / Math.max(1, values.length - 1);
  const x = (i: number) => side + i * step;
  const { y, zero, negative } = scaleOf(values, SIDE, h - line);
  return (
    <g>
      {negative && <ZeroLine y={zero} w={w} />}
      <polyline class="chart-line" points={values.map((v, i) => `${x(i)},${y(v)}`).join(" ")} fill="none" stroke={PALETTE[0]} stroke-width="2" />
      {values.length === 1 && <circle cx={x(0)} cy={y(values[0]!)} r="3" fill={PALETTE[0]} />}
      <Labels c={c} at={x} step={step} y={h - 4} char={CHAR * scale} />
    </g>
  );
}

function Pie({ c, w, h }: Box) {
  const values = nums(c.series[0]?.values ?? []).map(Math.abs);
  const total = values.reduce((a, b) => a + b, 0);
  if (total === 0) return null;
  const cx = w / 2;
  const cy = h / 2;
  const r = Math.max(1, Math.min(w, h) / 2 - 6);
  let angle = -Math.PI / 2;
  return (
    <g>
      {values.map((v, i) => {
        const a0 = angle;
        angle += (v / total) * Math.PI * 2;
        const title = <title>{`${c.series[0]?.labels[i] || i + 1}: ${v}`}</title>;
        if (v === total) {
          return (
            <circle key={i} class="chart-shape" cx={cx} cy={cy} r={r} fill={PALETTE[0]}>
              {title}
            </circle>
          );
        }
        const large = angle - a0 > Math.PI ? 1 : 0;
        const d = `M${cx},${cy} L${cx + r * Math.cos(a0)},${cy + r * Math.sin(a0)} A${r},${r} 0 ${large} 1 ${cx + r * Math.cos(angle)},${cy + r * Math.sin(angle)} Z`;
        return (
          <path key={i} class="chart-shape" d={d} fill={PALETTE[i % PALETTE.length]}>
            {title}
          </path>
        );
      })}
    </g>
  );
}

/** The chart's drawing, `w` by `h` pixels, or why there is none. */
export function ChartPicture({ c, w, h, quiet }: Box & { quiet?: boolean }) {
  // Drawn again only when it changes, not each time the grid scrolls.
  const scale = textScale();
  return useMemo(() => picture(c, w, h, quiet === true), [c, w, h, quiet, scale]);
}

function picture(c: ChartData, w: number, h: number, quiet: boolean) {
  if (!hasNumbers(c)) {
    const range = c.series[0]?.range;
    return <p class="chart-empty">{range ? `There are no numbers to draw in ${range}.` : "There are no numbers to draw."}</p>;
  }
  const Kind = c.kind === "bar" ? Bars : c.kind === "line" ? Line : Pie;
  return (
    <svg
      class="chart-picture"
      viewBox={`0 0 ${w} ${h}`}
      role={quiet ? undefined : "img"}
      aria-hidden={quiet ? "true" : undefined}
      aria-label={quiet ? undefined : inWords(c)}
    >
      <Kind c={c} w={w} h={h} />
    </svg>
  );
}

interface Props {
  charts: ChartData[];
  onAdd(kind: "bar" | "line" | "pie", title: string, values: string, labels: string): Promise<string | null>;
  /** Goes to a chart on the sheet. */
  onShow(id: number): void;
  onClose(): void;
}

export function Charts(p: Props) {
  const [kind, setKind] = useState<"bar" | "line" | "pie">("bar");
  const [title, setTitle] = useState("");
  const [values, setValues] = useState("");
  const [labels, setLabels] = useState("");
  const [problem, setProblem] = useState<string | null>(null);

  return (
    <aside class="side-panel" aria-label="Charts">
      <div class="side-head">
        <h2>Charts</h2>
        <button type="button" class="quiet" onClick={p.onClose}>
          Close
        </button>
      </div>
      {p.charts.length === 0 && <p class="hint">No charts on this sheet yet.</p>}
      {p.charts.length > 0 && (
        <>
          <p class="hint">Press a chart to go to it on the sheet. There you can move it, resize it or delete it.</p>
          <ul class="chart-list">
            {p.charts.map((c) => (
              <li key={c.id}>
                <button type="button" class="chart" aria-label={`Go to ${c.title}, ${c.kind} chart, ${spotName(spotOf(c))}`} onClick={() => p.onShow(c.id)}>
                  <span class="chart-name" dir="auto">
                    {c.title}
                  </span>
                  <ChartPicture c={c} w={270} h={140} quiet />
                </button>
              </li>
            ))}
          </ul>
        </>
      )}
      <form
        class="side-section"
        onSubmit={(e) => {
          e.preventDefault();
          void p.onAdd(kind, title, values.trim(), labels.trim()).then((m) => {
            setProblem(m);
            if (m === null) {
              setTitle("");
              setValues("");
              setLabels("");
            }
          });
        }}
      >
        <h3>Add a chart</h3>
        <label class="field-label" for="chart-kind">
          Kind
        </label>
        <select id="chart-kind" value={kind} onChange={(e) => setKind((e.target as HTMLSelectElement).value as typeof kind)}>
          <option value="bar">Bar</option>
          <option value="line">Line</option>
          <option value="pie">Pie</option>
        </select>
        <label class="field-label" for="chart-title">
          Title
        </label>
        <input id="chart-title" type="text" maxLength={200} value={title} onInput={(e) => setTitle((e.target as HTMLInputElement).value)} />
        <label class="field-label" for="chart-values">
          Numbers (for example B2:B10)
        </label>
        <input id="chart-values" type="text" maxLength={100} value={values} onInput={(e) => setValues((e.target as HTMLInputElement).value)} />
        <label class="field-label" for="chart-labels">
          Labels (optional, for example A2:A10)
        </label>
        <input id="chart-labels" type="text" maxLength={100} value={labels} onInput={(e) => setLabels((e.target as HTMLInputElement).value)} />
        <button type="submit" class="primary" aria-disabled={values.trim() === "" ? "true" : undefined}>
          Add chart
        </button>
        {problem && (
          <p class="problem" role="alert">
            {problem}
          </p>
        )}
      </form>
    </aside>
  );
}
