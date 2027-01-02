// The small example page in ../README.md. It is type-checked with the rest of
// packages/ (`npm run typecheck`), so what the README shows keeps compiling.
// It is not an app: nothing builds it, and no host answers `counter_add`.
import { useEffect, useState } from "preact/hooks";
import { type AppApi, startApp } from "@plutos/app";
import { call, onHostEvent } from "@plutos/app/appbridge";
import { Button } from "@plutos/app/components/Button";

const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

function Counter({ app }: { app: AppApi }) {
  // What the host kept the last time (null the first time).
  const [total, setTotal] = useState(Number(app.restored ?? "0") || 0);
  const [problem, setProblem] = useState<string | null>(null);

  // Keep the number with the window, and show it in the title.
  useEffect(() => {
    app.saveState(String(total));
    app.setTitle(`Count ${total}`);
  }, [total]);

  // Something the host pushes: `{ "event": "reset" }`.
  useEffect(
    () =>
      onHostEvent((event) => {
        if ((event as { event?: unknown } | null)?.event === "reset") setTotal(0);
      }),
    [],
  );

  const add = (): void => {
    setProblem(null);
    call({ call: "counter_add", args: { by: 1 } }).then(
      (reply) => setTotal((reply as { total: number }).total),
      (e: unknown) => setProblem(words(e)),
    );
  };

  return (
    <main>
      <p role="status">Count: {total}</p>
      <Button primary onClick={add}>
        Add one
      </Button>
      {problem !== null ? <p role="alert">{problem}</p> : null}
    </main>
  );
}

startApp((app) => <Counter app={app} />, { look: "light" });
