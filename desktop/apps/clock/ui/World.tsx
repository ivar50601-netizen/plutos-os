// The time in other cities, and the line that finds one to add.
import { useEffect, useRef, useState } from "preact/hooks";
import type { ClockCall } from "./gen/ClockCall";
import type { ClockCity } from "./gen/ClockCity";
import type { ClockFound } from "./gen/ClockFound";
import type { ClockFoundReply } from "./gen/ClockFoundReply";
import { call as appCall } from "@plutos/app/appbridge";
import { Button } from "@plutos/app/components/Button";
import { Figures, GoneRow, Page, RowText, UndoAdded, useAdded, Words } from "./parts";
import { type Clock, withGone } from "./state";

function CityRow({ clock, city }: { clock: Clock; city: ClockCity }) {
  const { id, name, time, apart } = city;
  const at = `city-${id}`;
  const { row, added } = useAdded(clock, "city", id, [name, time, apart].filter(Boolean).join(", "));
  const call = { call: "clock_remove_city", args: { id } } as const;
  const remove = () => {
    const place = clock.view.cities.indexOf(city);
    clock.remove(at, call, { kind: "city", id, place, time, name, word: "Removed", back: { call: "clock_add_city", args: { id, at: place } } });
  };
  return (
    <li class={added ? "row added" : "row"} ref={row}>
      <div class="row-text">
        <RowText time={time} name={name} more={apart} />
      </div>
      {added ? (
        <UndoAdded clock={clock} at={at} call={call} then="city" />
      ) : (
        <Button class="remove" data-at={at} data-pap-key={`clock.city.${id}.remove`} aria-label={`Remove ${name}`} onClick={remove}>
          Remove
        </Button>
      )}
      <Words clock={clock} at={at} />
    </li>
  );
}

function AddCity({ clock }: { clock: Clock }) {
  const text = clock.kept.city.trim();
  /** What was found, and for which text. */
  const [found, setFound] = useState<{ text: string; cities: ClockFound[] }>({ text: "", cities: [] });
  const [chosen, setChosen] = useState(0);
  const [here, setHere] = useState(false);
  /** The last answer found nothing: that is said until one finds something, not at each key. */
  const [none, setNone] = useState(false);
  /** Enter was pressed before the answer was there. */
  const enter = useRef(false);
  const list = useRef<HTMLUListElement>(null);

  const has = (city: ClockFound) => clock.view.cities.some((c) => c.id === city.id);
  // The answer comes once the host has written its file, which can take seconds: another city can be
  // found and added meanwhile, and what is typed by then stays.
  const add = (city: ClockFound | undefined) => {
    if (!city || has(city)) return;
    const typed = clock.kept.city;
    const call = { call: "clock_add_city", args: { id: city.id, at: null } } as const;
    clock.ask(
      "city",
      call,
      () => {
        clock.keep((k) => (k.city === typed ? { city: "" } : {}));
        clock.added("city", city.id);
      },
      `city-add-${city.id}`,
    );
  };

  useEffect(() => {
    let latest = true;
    const answer = (cities: ClockFound[]) => {
      if (!latest) return;
      setFound({ text, cities });
      setNone(text !== "" && cities.length === 0);
      setChosen(0);
      if (enter.current) add(cities[0]);
      enter.current = false;
    };
    if (text === "") answer([]);
    else {
      appCall<ClockCall>({ call: "clock_find_city", args: { text } }).then(
        (reply) => answer((reply as ClockFoundReply).cities),
        () => answer([]),
      );
    }
    return () => {
      latest = false;
    };
  }, [text]);
  useEffect(() => list.current?.children[chosen]?.scrollIntoView({ block: "nearest" }), [chosen]);

  const { cities } = found;
  const open = here && text !== "" && cities.length > 0;
  const onKeyDown = (e: KeyboardEvent) => {
    const by = e.key === "ArrowDown" ? 1 : e.key === "ArrowUp" ? -1 : 0;
    if (by !== 0 && open) setChosen((chosen + by + cities.length) % cities.length);
    else if (e.key === "Enter" && text !== "") {
      if (found.text === text) add(cities[chosen]);
      else enter.current = true;
    } else if (e.key === "Escape" && clock.kept.city !== "") clock.keep({ city: "" });
    else return;
    e.preventDefault();
  };
  return (
    <>
      {open && (
        // A press on it leaves the keyboard in the line.
        <ul id="found" class="found" role="listbox" aria-label="Cities" ref={list} onMouseDown={(e) => e.preventDefault()}>
          {cities.map((city, i) => (
            <li
              key={city.id}
              id={`found-${i}`}
              role="option"
              aria-selected={i === chosen ? "true" : "false"}
              aria-disabled={has(city) ? "true" : undefined}
              onMouseMove={() => setChosen(i)}
              onClick={() => add(city)}
            >
              <bdi>{city.name}</bdi> <span>{has(city) ? `${city.country}, in your list already` : city.country}</span>
            </li>
          ))}
        </ul>
      )}
      <div class="ask find">
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <circle cx="11" cy="11" r="6.5" />
          <path d="M16 16l4.5 4.5" />
        </svg>
        <input
          type="text"
          role="combobox"
          data-at="city"
          data-pap-key="clock.city"
          aria-label="Add a city"
          aria-autocomplete="list"
          aria-expanded={open ? "true" : "false"}
          aria-controls="found"
          aria-activedescendant={open ? `found-${chosen}` : undefined}
          placeholder="Add a city"
          autocomplete="off"
          spellcheck={false}
          maxLength={200}
          value={clock.kept.city}
          onInput={(e) => {
            clock.keep({ city: e.currentTarget.value });
            clock.unsay("city");
            enter.current = false;
          }}
          onFocus={() => setHere(true)}
          onBlur={() => setHere(false)}
          onKeyDown={onKeyDown}
        />
      </div>
      <Words clock={clock} at="city" words={none && text !== "" ? "No city by that name." : undefined} />
    </>
  );
}

export function World({ clock }: { clock: Clock }) {
  const { view, undo } = clock;
  const rows = withGone(view.cities, "city", undo.gone);
  return (
    <Page title="World clock" foot={<AddCity clock={clock} />}>
      <Figures text={view.time} />
      <div class="sentence">
        <p>{view.date && `${view.date}, where you are.`}</p>
      </div>
      {rows.length > 0 && (
        <ul role="list" class="rows apart" aria-label="Cities">
          {rows.map((c) => ("back" in c ? <GoneRow key={c.id} clock={clock} gone={c} /> : <CityRow key={c.id} clock={clock} city={c} />))}
        </ul>
      )}
    </Page>
  );
}
