# @plutos/app

What the page of a Plutos app is built from: the app frame, the client that
calls the host, the components and the style sheets. The built-in apps
(`desktop/ui/src/apps/*`) and the apps in their own folders
(`desktop/apps/<dir>/ui`) all use it. The System monitor
(`desktop/apps/monitor/ui/index.tsx`) is a real page to copy.

A page never touches the computer itself. It draws, and it asks the host
(the app's backend, through `pikko-app`) for everything else.

## `startApp`

```ts
import { type AppApi, startApp } from "@plutos/app";

startApp((app: AppApi) => <Page app={app} />, { look: "light" });
```

`startApp(body, opts?)` draws the app frame in the page's `#root`, follows high
contrast, and starts the handshake: after the first frame it calls `app_ready`.
`body` is not drawn until the host has answered, so `app` is always complete.
If the host refuses `app_ready`, `body` is never drawn: the frame shows
"This app couldn't start." and the host's words, as an alert a screen reader
reads, and logs the error.

- `look` is `"dark"` (the default) or `"light"` (the white apps; the monitor
  uses it).
- The frame has no title bar: the window's is the compositor's.

## `AppApi`

What the host hands the page's body:

| Name | What it is |
|---|---|
| `restored` | The text the last `saveState` kept for this window, or `null` the first time. |
| `launch` | How the window was asked for (flags the app's manifest names), or `null`. Words and tokens, never paths. |
| `saveState(state)` | Keeps `state` (at most 32 KB) for the next start. The page is gone while the app is hidden, and this is how it comes back. |
| `setTitle(title)` | Sets the window's title (at most 120 characters). |
| `close()` | Asks the host to close the window. |

`saveState`, `setTitle` and `close` don't wait: a refusal is only logged.

## Calling the host

```ts
import { call } from "@plutos/app/appbridge";

const reply = await call({ call: "counter_add", args: { by: 1 } });
```

- `call({ call, args? })` sends one call and resolves with the host's answer.
  If the host refuses it, the promise rejects with an `Error` whose message is
  the host's words; show them, never swallow them.
- A call's name starts with a namespace the app owns (`owns` in its
  `app.toml`, `monitor_` for the monitor). `app_` and `pap_` calls are the
  host's own; the frame makes them for you.
- `call` takes any call. `appCall` is the same for the built-in apps' typed
  `AppCall`. An app in its own folder gets its backend's types written to
  `ui/gen/` by the backend's tests: `call<MonitorCall>({ ... })` then checks
  the call's name and arguments.
- The answer arrives as `unknown`. Check or cast it where you use it.
- `embedded` is `true` when the page is an editor inside an Office tab, whose
  calls go through the Office page.

## Events from the host

```ts
import { onAppMenu, onHostEvent } from "@plutos/app/appbridge";

const stop = onHostEvent((event) => { /* the event's JSON, parsed */ });
const stopMenu = onAppMenu((item) => { /* an id from the app's menu */ });
```

- `onHostEvent(cb)` calls `cb` with each event the host pushes. The text is
  parsed and never evaluated, so check its shape before you use it.
- `onAppMenu(cb)` calls `cb` with the id of each item chosen from the app's
  menu in the menu bar. Ignore an id you don't know.
- Both return a function that stops listening. Return it from a `useEffect`.

## Components and styles

Import by path, from `@plutos/app`'s own folders:

```ts
import { Button } from "@plutos/app/components/Button";
import "./page.css"; // your own
```

- Components are in `src/components/` (`Button`, `Card`, `Chip`, `Menu`,
  `Segmented`, `Slider`, `Tile` and more). They bring markup, class names and
  keyboard behaviour, but **no style sheet**: the app's own CSS styles
  `.btn`, `.card` and the rest.
- `startApp` already loads `base.css` (which pulls in `tokens.css`, `hc.css`
  and `motion.css`) and the frame's `app.css`. Use the tokens (`var(--ink)`,
  `var(--brand)`, `var(--fs-body)`) in your own CSS. A font size that is not a
  token needs a reason beside it (`npm run lint` checks).
- `@plutos/app/frame/pap` has `startPap()`, which publishes the page's tree
  for the assistant. Call it once in an effect; Notes, Calculator and Clock do (the
  monitor doesn't).

## A small page

The page below is `example/index.tsx` in this folder. It is type-checked with
the rest of `packages/` by `npm run typecheck`, so it keeps compiling.

```tsx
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
```

To start a whole app, with its manifest and backend, see
[`desktop/apps/README.md`](../../../apps/README.md).
