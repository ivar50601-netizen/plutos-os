// What Weather shows, for its tests. All of it is made up.
import type { WeatherIcon } from "../ui/gen/WeatherIcon";
import type { WeatherView } from "../ui/gen/WeatherView";

export const OSLO = { id: 3143244, name: "Oslo", country: "Norway", called: "Oslo" };
export const MUMBAI = { id: 1275339, name: "Mumbai", country: "India", called: "Mumbai" };
export const LONDON = { id: 6058560, name: "London", country: "Canada", called: "London, Canada" };

const SKIES: [WeatherIcon, string][] = [
  ["sun_cloud", "Partly cloudy"],
  ["cloud", "Cloudy"],
  ["snow", "Light snow"],
  ["sleet", "Heavy sleet showers"],
  ["rain", "Rain"],
  ["thunder", "Heavy rain showers and thunder"],
  ["fog", "Fog"],
  ["moon_cloud", "Mostly clear"],
  ["moon", "Clear"],
  ["sun", "Sunny"],
];
const sky = (i: number) => {
  const [icon, words] = SKIES[i % SKIES.length]!;
  return { icon, words };
};
const DATES = ["Rest of today", "Tomorrow", "Friday 25 December", "Saturday 26 December", "Sunday 27 December", "Monday 28 December", "Tuesday 29 December", "Wednesday 30 December", "Thursday 31 December"];

const VIEW: WeatherView = {
  places: [OSLO, MUMBAI, LONDON],
  shown: OSLO.id,
  units: "ms",
  now: { temperature: "−3°", sky: { icon: "snow", words: "Light snow" }, rain: "0.4 mm until 15:00", wind: "3 m/s from the south-west", humidity: "81%" },
  hours: Array.from({ length: 24 }, (_, i) => ({
    time: `${(15 + i) % 24}:00`,
    sky: sky(i),
    temperature: i % 5 ? `−${i % 5}°` : "0°",
    rain: i % 10 > 1 && i % 10 < 6 ? `0.${i % 10} mm` : null,
  })),
  days: DATES.map((day, i) => ({ day, sky: sky(i), low: `−${i + 4}°`, high: `${i}°`, rain: `${i}.4 mm`, wind: `${i + 2} m/s` })),
  updated: "Updated today at 14:05",
  zone: null,
  stale: null,
  trouble: null,
  next_ms: 600_000,
  source: { name: "MET Norway", credit: "Based on data from MET Norway", licence: "CC BY 4.0" },
};

/** Oslo's weather, but for `change`. */
export const weather = (change: Partial<WeatherView> = {}): WeatherView => ({ ...structuredClone(VIEW), ...change });

/** There was no forecast yet. */
export const UNKNOWN = { now: null, hours: [], days: [], updated: null } satisfies Partial<WeatherView>;
export const NOWHERE = weather({ ...UNKNOWN, places: [], shown: null, units: "kmh" });

export const NO_ANSWER = { words: "MET Norway didn't answer. Try again in a moment.", again: true, settings: false };
export const DEVICE_ONLY = {
  words: "This device only is on, so Weather doesn't ask for a forecast. You can turn it off in Settings, under AI & privacy.",
  again: false,
  settings: true,
};
