// The line that finds a city by its name, as Clock's does.
import { useEffect, useRef, useState } from "preact/hooks";
import { call } from "@plutos/app/appbridge";
import type { WeatherCall } from "./gen/WeatherCall";
import type { WeatherFoundReply } from "./gen/WeatherFoundReply";
import type { WeatherPlace } from "./gen/WeatherPlace";

/** `add` says whether it was added. With `about`, what the line is described by, it has the keyboard at once. */
export function Find({ add, about }: { add(id: number): Promise<boolean>; about?: string }) {
  const [typed, setTyped] = useState("");
  const text = typed.trim();
  /** What was found, and for which text. */
  const [found, setFound] = useState<{ text: string; places: WeatherPlace[] }>({ text: "", places: [] });
  const [chosen, setChosen] = useState(0);
  const [here, setHere] = useState(false);
  /** Enter was pressed before the answer was there. */
  const enter = useRef(false);
  const list = useRef<HTMLUListElement>(null);
  const line = useRef<HTMLInputElement>(null);

  const take = async (place: WeatherPlace | undefined) => {
    if (place && (await add(place.id))) setTyped((now) => (now === typed ? "" : now));
  };

  useEffect(() => {
    if (about) line.current?.focus();
  }, []);
  useEffect(() => {
    let latest = true;
    const answer = (places: WeatherPlace[]) => {
      if (!latest) return;
      setFound({ text, places });
      setChosen(0);
      if (enter.current) void take(places[0]);
      enter.current = false;
    };
    if (text === "") answer([]);
    else {
      call<WeatherCall>({ call: "weather_find", args: { text } }).then(
        (reply) => answer((reply as WeatherFoundReply).places),
        () => answer([]),
      );
    }
    return () => {
      latest = false;
    };
  }, [text]);
  useEffect(() => list.current?.children[chosen]?.scrollIntoView({ block: "nearest" }), [chosen]);

  const { places } = found;
  const open = here && text !== "" && places.length > 0;
  const onKeyDown = (e: KeyboardEvent) => {
    const by = e.key === "ArrowDown" ? 1 : e.key === "ArrowUp" ? -1 : 0;
    if (by !== 0 && open) setChosen((chosen + by + places.length) % places.length);
    else if (e.key === "Enter" && text !== "") {
      if (found.text === text) void take(places[chosen]);
      else enter.current = true;
    } else if (e.key === "Escape" && typed !== "") setTyped("");
    else return;
    e.preventDefault();
  };
  return (
    <div class="find">
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <circle cx="11" cy="11" r="6.5" />
        <path d="M16 16l4.5 4.5" />
      </svg>
      <input
        ref={line}
        type="text"
        role="combobox"
        aria-label="Add a city"
        aria-describedby={about}
        aria-autocomplete="list"
        aria-expanded={open ? "true" : "false"}
        aria-controls="found"
        aria-activedescendant={open ? `found-${chosen}` : undefined}
        placeholder="Add a city"
        autocomplete="off"
        spellcheck={false}
        maxLength={200}
        value={typed}
        onInput={(e) => {
          setTyped(e.currentTarget.value);
          enter.current = false;
        }}
        onFocus={() => setHere(true)}
        onBlur={() => setHere(false)}
        onKeyDown={onKeyDown}
      />
      {open && (
        // A press on it leaves the keyboard in the line.
        <ul id="found" class="found" role="listbox" aria-label="Cities" ref={list} onMouseDown={(e) => e.preventDefault()}>
          {places.map((place, i) => (
            <li
              key={place.id}
              id={`found-${i}`}
              role="option"
              aria-selected={i === chosen ? "true" : "false"}
              onMouseMove={() => setChosen(i)}
              onClick={() => void take(place)}
            >
              <bdi>{place.name}</bdi><span>, {place.country}</span>
            </li>
          ))}
        </ul>
      )}
      <p class="none" role="alert">
        {text !== "" && found.text !== "" && places.length === 0 ? "No city by that name. Try a bigger one nearby." : ""}
      </p>
    </div>
  );
}
