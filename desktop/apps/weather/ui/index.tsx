// Weather: now, the next hours and the next days, in the cities the person chose.
import { useEffect, useRef, useState } from "preact/hooks";
import type { WeatherCall } from "./gen/WeatherCall";
import type { WeatherDay } from "./gen/WeatherDay";
import type { WeatherHour } from "./gen/WeatherHour";
import type { WeatherNow } from "./gen/WeatherNow";
import type { WeatherPlace } from "./gen/WeatherPlace";
import type { WeatherSite } from "./gen/WeatherSite";
import type { WeatherUnits } from "./gen/WeatherUnits";
import type { WeatherView } from "./gen/WeatherView";
import { startApp } from "@plutos/app";
import { call as ask, onHostEvent } from "@plutos/app/appbridge";
import { Button } from "@plutos/app/components/Button";
import { type Option, Segmented } from "@plutos/app/components/Segmented";
import { followContrast } from "../../../ui/src/lib/a11y";
import { Find } from "./Find";
import { SkyIcon } from "./icons";
import "./weather.css";

const UNITS: Option<WeatherUnits>[] = [
  { value: "kmh", label: "°C, km/h" },
  { value: "ms", label: "°C, m/s" },
  { value: "mph", label: "°C, mph" },
  { value: "fahrenheit", label: "°F, mph" },
];

const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

function Now({ now }: { now: WeatherNow }) {
  const facts = [
    ["Rain or snow", now.rain],
    ["Wind", now.wind],
    ["Humidity", now.humidity],
  ] as const;
  return (
    <section class="now" aria-label="Now">
      <SkyIcon sky={now.sky} />
      <div>
        <p class="temperature">{now.temperature}</p>
        <p>{now.sky?.words}</p>
      </div>
      <dl>
        {facts.map(([name, value]) =>
          value === null ? null : (
            <div key={name}>
              <dt>{name}</dt>
              <dd>{value}</dd>
            </div>
          ),
        )}
      </dl>
    </section>
  );
}

function Hours({ hours }: { hours: WeatherHour[] }) {
  return (
    <section aria-labelledby="hours">
      <h2 id="hours">Next hours</h2>
      <ol class="hours" role="list">
        {hours.map((h, i) => (
          <li key={i}>
            <span class="quiet">{h.time}</span> <SkyIcon sky={h.sky} words /> <span class="strong">{h.temperature}</span>{" "}
            <span class="quiet">{h.rain}</span>
          </li>
        ))}
      </ol>
    </section>
  );
}

function Days({ days }: { days: WeatherDay[] }) {
  return (
    <section aria-labelledby="days">
      <h2 id="days">Next days</h2>
      <table>
        <thead>
          <tr>
            <th scope="col">Day</th>
            <th scope="col">Sky</th>
            <th scope="col">Rain or snow</th>
            <th scope="col">Wind</th>
            <th scope="col">Low</th>
            <th scope="col">High</th>
          </tr>
        </thead>
        <tbody>
          {days.map((d) => (
            <tr key={d.day}>
              <th scope="row">{d.day}</th>
              <td>
                <span class="with-sky">
                  <SkyIcon sky={d.sky} />
                  <span>{d.sky?.words}</span>
                </span>
              </td>
              <td>{d.rain}</td>
              <td>{d.wind}</td>
              <td>{d.low}</td>
              <td class="strong">{d.high}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </section>
  );
}

function Weather() {
  const [view, setView] = useState<WeatherView | null>(null);
  const [refused, setRefused] = useState("");
  /** How many times a newer forecast is being asked for, and whether the person wants it. */
  const [asking, setAsking] = useState(0);
  const [wanted, setWanted] = useState(false);
  const [hidden, setHidden] = useState(document.hidden);
  /** What was pressed, until the last change is answered. */
  const [pressed, setPressed] = useState<{ shown?: number; units?: WeatherUnits }>({});
  const changes = useRef(0);
  const [removed, setRemoved] = useState<{ place: WeatherPlace; at: number } | null>(null);
  /** What has the keyboard. */
  const held = useRef<HTMLElement | null>(null);
  const undo = useRef<HTMLButtonElement>(null);
  const title = useRef<HTMLHeadingElement>(null);

  const call = async (body: WeatherCall, done?: () => void): Promise<boolean> => {
    try {
      setView((await ask<WeatherCall>(body)) as WeatherView);
      done?.();
      return true;
    } catch (e) {
      setRefused(words(e));
      return false;
    }
  };
  const refresh = async (again: boolean) => {
    setWanted(again);
    setAsking((n) => n + 1);
    await call({ call: "weather_refresh", args: { again } });
    setAsking((n) => n - 1);
  };
  /** Something the person does. The result says whether it was done. */
  const change = async (body: WeatherCall, done?: () => void): Promise<boolean> => {
    setRefused("");
    changes.current += 1;
    const change = changes.current;
    const did = await call(body, done);
    if (change === changes.current) setPressed({});
    if (did) void refresh(false);
    return did;
  };
  const add = (id: number, at: number | null) => change({ call: "weather_add", args: { id, at } }, () => setRemoved(null));
  const show = (id: number) => {
    setPressed((p) => ({ ...p, shown: id }));
    return change({ call: "weather_show", args: { id } }, () => setRemoved(null));
  };
  const setUnits = (units: WeatherUnits) => {
    setPressed((p) => ({ ...p, units }));
    return change({ call: "weather_set_units", args: { units } });
  };
  const remove = (place: WeatherPlace, at: number) =>
    change({ call: "weather_remove", args: { id: place.id } }, () => setRemoved({ place, at }));
  const open = (what: WeatherSite) => {
    setRefused("");
    ask<WeatherCall>({ call: "weather_open", args: { what } }).catch((e: unknown) => setRefused(words(e)));
  };

  useEffect(() => {
    const wake = () => {
      setHidden(document.hidden);
      if (!document.hidden) void refresh(false);
    };
    void call({ call: "weather_view" }).then(wake);
    const deaf = onHostEvent((e) => {
      if ((e as { event?: unknown } | null)?.event === "online") wake();
    });
    document.addEventListener("visibilitychange", wake);
    window.addEventListener("focus", wake);
    return () => {
      deaf();
      document.removeEventListener("visibilitychange", wake);
      window.removeEventListener("focus", wake);
    };
  }, []);
  useEffect(() => {
    if (hidden || !view?.next_ms || view.shown === null) return undefined;
    const id = setTimeout(() => void refresh(false), view.next_ms);
    return () => clearTimeout(id);
  }, [view, hidden]);
  // What had the keyboard is gone: it goes to what came of it.
  useEffect(() => {
    if (!held.current || held.current.isConnected) return;
    held.current = null;
    (undo.current ?? title.current)?.focus();
  });

  const at = view?.places.findIndex((p) => p.id === view.shown) ?? -1;
  const place = view?.places[at];
  const trouble = view?.trouble;
  const alert = (
    <p class="refused" role="alert">
      {refused}
    </p>
  );
  if (!view) return <main class="weather">{alert}</main>;

  const { now, hours, days, source, updated } = view;
  const waits = asking > 0 && (wanted || !(updated || trouble));
  const sends = (
    <p id="sends" class="quiet">
      The forecast comes from {source.name}. Weather sends it where the city is, and never where you are. {source.name} also sees and keeps
      your internet address.
    </p>
  );
  return (
    <main
      class="weather"
      onFocusCapture={(e) => {
        held.current = e.target as HTMLElement;
      }}
      onBlurCapture={() => {
        held.current = null;
      }}
    >
      {!place && (
        <div class="intro">
          <h1 tabIndex={-1}>Weather</h1>
          <p>Add a city to see its weather.</p>
        </div>
      )}
      <div class="top">
        {place && view.places.length > 1 && (
          <Segmented label="Cities" options={view.places.map((p) => ({ value: p.id, label: p.called }))} value={pressed.shown ?? place.id} onChange={(id) => void show(id)} />
        )}
        <Find add={(id) => add(id, null)} about={place ? undefined : "sends"} />
      </div>
      {alert}
      {removed && (
        <p class="line">
          <span>
            <bdi>{removed.place.name}</bdi> was removed.
          </span>
          <Button btnRef={undo} aria-label={`Undo: ${removed.place.name} was removed`} onClick={() => void add(removed.place.id, removed.at)}>
            Undo
          </Button>
        </p>
      )}
      {!place && sends}
      {place && (
        <>
          <div class="head">
            <h1 ref={title} tabIndex={-1}>
              <bdi>{place.name}</bdi>
            </h1>
            <p class="quiet">
              <bdi>{place.country}</bdi>
            </p>
            <Button key={place.id} aria-label={`Remove ${place.name}`} onClick={() => void remove(place, at)}>
              Remove
            </Button>
          </div>
          <div class="told">
            {updated && <p class="quiet">{updated}</p>}
            {view.stale && <p>{view.stale}</p>}
            {view.zone && <p class="quiet">{view.zone}</p>}
            <p role="status">{waits ? "Getting the forecast…" : trouble?.words}</p>
          </div>
          {trouble && (trouble.again || trouble.settings) && (
            <p class="line">
              {trouble.again && (
                <Button busy={asking > 0} onClick={() => void refresh(true)}>
                  Try again
                </Button>
              )}
              {trouble.settings && <Button onClick={() => open("settings")}>Open Settings</Button>}
            </p>
          )}
          {now && <Now now={now} />}
          {hours.length > 0 && <Hours hours={hours} />}
          {days.length > 0 && <Days days={days} />}
          <footer>
            <div class="line">
              <span aria-hidden="true">Units</span>
              <Segmented label="Units" options={UNITS} value={pressed.units ?? view.units} onChange={(units) => void setUnits(units)} />
            </div>
            <p class="line">
              <Button class="link" onClick={() => open("source")}>
                {source.credit}
              </Button>
              <Button class="link" aria-label={`Licence: ${source.licence}`} onClick={() => open("licence")}>
                {source.licence}
              </Button>
            </p>
            {sends}
          </footer>
        </>
      )}
      <p class="sr" role="status">
        {place && now ? [place.called, now.temperature, now.sky?.words].filter(Boolean).join(", ") : ""}
      </p>
    </main>
  );
}

const contrast = followContrast();
onHostEvent((e) => {
  const event = e as { event?: unknown; data?: { high?: unknown } } | null;
  if (event?.event === "contrast") contrast(event.data?.high === true);
});
startApp(() => <Weather />, { look: "light" });
