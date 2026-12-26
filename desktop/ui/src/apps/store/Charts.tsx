// Charts: Flathub's most installed games or apps over the last month, and the
// highest rated among them. Every number is a real one: what isn't known isn't
// shown, and nothing says how an app moved, as nobody publishes that.
import { useEffect } from "preact/hooks";
import { Failed, Notes, Quiet, RATED_BY, Row, Section, StarLine } from "./parts";
import { useStore } from "./state";
import { type ChartKind, sourceKey } from "./types";

const KINDS: { value: ChartKind; label: string }[] = [
  { value: "games", label: "Games" },
  { value: "apps", label: "Apps" },
];

export function Charts() {
  const { ready, charts, chart, loadCharts, setChart } = useStore();
  useEffect(() => {
    if (ready) loadCharts(chart);
  }, [ready, chart]);
  const got = charts[chart] ?? null;
  const c = got && "ok" in got ? got.ok : null;
  const first = new Set(c?.installed.map((a) => sourceKey(a.source, a.id)));
  return (
    <>
      <div class="title-line">
        <h1 tabIndex={-1}>Charts</h1>
        <div class="kinds" role="group" aria-label="Charts of">
          {KINDS.map((k) => (
            <button
              key={k.value}
              type="button"
              class="chip kind"
              aria-pressed={k.value === chart ? "true" : "false"}
              data-pap-key={`store.chart.${k.value}`}
              onClick={() => setChart(k.value)}
            >
              {k.label}
            </button>
          ))}
        </div>
      </div>
      {ready && got === null ? <Quiet>Getting the charts…</Quiet> : null}
      {got && "error" in got ? <Failed text={got.error} again={() => loadCharts(chart, true)} /> : null}
      {c ? <Notes old={c.old_line} /> : null}
      {c && c.installed.length === 0 ? <p class="empty">Nothing here yet.</p> : null}
      {c && c.installed.length > 0 ? (
        <div class="halves">
          <Section title="Most installed last month">
            <ol class="rows" aria-label="Most installed last month">
              {c.installed.map((a, i) => (
                <Row key={sourceKey(a.source, a.id)} entry={a} rank={i + 1} place="installed." line={`${a.installs.toLocaleString()} ${a.installs === 1 ? "install" : "installs"}`} />
              ))}
            </ol>
            <p class="hint">Counted by Flathub.</p>
          </Section>
          {c.rated === null ? (
            <Section title="Highest rated">
              <p class="hint">Ratings can't be reached right now.</p>
            </Section>
          ) : c.rated.length > 0 ? (
            <Section title="Highest rated">
              <ol class="rows" aria-label="Highest rated">
                {c.rated.map((a, i) => (
                  <Row key={sourceKey(a.source, a.id)} entry={a} rank={i + 1} place="rated." waits={!first.has(sourceKey(a.source, a.id))} line={<StarLine rating={a.rating} />} />
                ))}
              </ol>
              <p class="hint">Of Flathub's most installed {chart}, those with 30 ratings or more. {RATED_BY}</p>
            </Section>
          ) : null}
        </div>
      ) : null}
    </>
  );
}
