// The sky in line drawings. The words are always beside them, or hidden for a screen reader.
import type { JSX } from "preact";
import type { WeatherIcon } from "./gen/WeatherIcon";
import type { WeatherSky } from "./gen/WeatherSky";

const CLOUD = "M7.4 18.5a4.2 4.2 0 0 1-.6-8.36 5.7 5.7 0 0 1 11-.02 4.2 4.2 0 0 1-.6 8.38z";
const MOON = "M19.6 14.3A8 8 0 1 1 9.7 4.4a6.4 6.4 0 0 0 9.9 9.9z";

/** What falls from it, or lies under it. */
const Under = ({ d, dots }: { d: string; dots?: boolean }) => (
  <>
    <path d={CLOUD} transform="translate(0 -4.5)" />
    <path class={dots ? "falls dots" : "falls"} d={d} />
  </>
);

const DRAWN: Record<WeatherIcon, JSX.Element> = {
  sun: (
    <>
      <circle cx="12" cy="12" r="4.2" />
      <path d="M12 2.8v2.4M12 18.8v2.4M2.8 12h2.4M18.8 12h2.4M5.5 5.5l1.7 1.7M16.8 16.8l1.7 1.7M5.5 18.5l1.7-1.7M16.8 7.2l1.7-1.7" />
    </>
  ),
  moon: <path d={MOON} />,
  sun_cloud: (
    <>
      <path d="M8.6 2.6v1.6M3 8.2h1.6M4.6 4.2l1.2 1.2M12.6 4.2l-1.2 1.2M5.6 10.6a3.6 3.6 0 1 1 6.3-3.5" />
      <path d={CLOUD} transform="translate(1.6 2.2)" />
    </>
  ),
  moon_cloud: (
    <>
      <path d="M5.5 11A4.7 4.7 0 0 1 8.8 2.9a4 4 0 0 0 3.6 4" />
      <path d={CLOUD} transform="translate(1.6 2.2)" />
    </>
  ),
  cloud: <path d={CLOUD} />,
  fog: <Under d="M5 17.5h14M8 21h8" />,
  rain: <Under d="M8.6 17l-1.2 3.6M12.6 17l-1.2 3.6M16.6 17l-1.2 3.6" />,
  sleet: (
    <>
      <Under d="M8.6 17l-1.2 3.6M16.6 17l-1.2 3.6" />
      <path class="falls dots" d="M12 17.4v.01M11.4 20.8v.01" />
    </>
  ),
  snow: <Under dots d="M8 17.4v.01M12 17.4v.01M16 17.4v.01M10 20.8v.01M14 20.8v.01" />,
  thunder: <Under d="M12.8 12.4l-2.6 4.2h3.6l-2.6 4.2" />,
};

/** With `words`, they are read but not seen. */
export function SkyIcon({ sky, words }: { sky: WeatherSky | null; words?: boolean }) {
  if (!sky) return null;
  return (
    <span class="sky" title={words ? sky.words : undefined}>
      <svg viewBox="0 0 24 24" aria-hidden="true" data-icon={sky.icon}>
        {DRAWN[sky.icon]}
      </svg>
      {words && <span class="sr">{sky.words}</span>}
    </span>
  );
}
