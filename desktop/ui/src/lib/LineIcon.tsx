// The line icons on the white apps' buttons, from the design boards (24 x 24).
// They only decorate: the button around one carries its name.

const PATHS = {
  search: ["M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14z", "M20 20l-4-4"],
  grid: ["M4 4h6v6H4z", "M14 4h6v6h-6z", "M4 14h6v6H4z", "M14 14h6v6h-6z"],
  list: ["M4 6h16", "M4 12h16", "M4 18h16"],
  more: ["M5 12h.01", "M12 12h.01", "M19 12h.01"],
  previous: ["M19 5v14l-10-7z", "M5 5v14"],
  next: ["M5 5v14l10-7z", "M19 5v14"],
  pause: ["M9 5v14", "M15 5v14"],
  play: ["M7 5v14l11-7z"],
  // The App store's kinds of apps.
  picture: ["M4 5h16v14H4z", "M4 16l5-5 4 4 2-2 5 5"],
  page: ["M6 3h8l4 4v14H6z", "M14 3v4h4"],
  music: ["M9 17V5l10-2v12", "M9 17a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0z", "M19 15a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0z"],
  book: ["M12 7c-2-2-5-2-8-2v13c3 0 6 0 8 2 2-2 5-2 8-2V5c-3 0-6 0-8 2z", "M12 7v13"],
  globe: ["M12 3.5a8.5 8.5 0 1 0 0 17 8.5 8.5 0 0 0 0-17z", "M3.5 12h17", "M12 3.5c5 5 5 12 0 17", "M12 3.5c-5 5-5 12 0 17"],
  code: ["M8 7l-5 5 5 5", "M16 7l5 5-5 5"],
  heart: ["M12 20l-7.4-7.6a4.6 4.6 0 0 1 7.4-5.2 4.6 4.6 0 0 1 7.4 5.2z"],
  flask: ["M9 3h6", "M10 3v6l-5 10a1.4 1.4 0 0 0 1.3 2h11.4a1.4 1.4 0 0 0 1.3-2L14 9V3", "M7.5 15h9"],
  sliders: ["M4 7h10", "M18 7h2", "M4 17h4", "M12 17h8", "M16 5a2 2 0 1 0 0 4 2 2 0 0 0 0-4z", "M10 15a2 2 0 1 0 0 4 2 2 0 0 0 0-4z"],
  screen: ["M4 5h16v11H4z", "M12 16v4", "M8 20h8"],
  link: ["M10 14a4 4 0 0 0 6 0l3-3a4 4 0 0 0-6-6l-1 1", "M14 10a4 4 0 0 0-6 0l-3 3a4 4 0 0 0 6 6l1-1"],
  bolt: ["M13 3L5 14h6l-1 7 8-11h-6z"],
} as const;

export type LineIconName = keyof typeof PATHS;

export function LineIcon({ name, size = 16 }: { name: LineIconName; size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width={name === "more" ? 3 : 2}
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      {PATHS[name].map((d) => (
        <path key={d} d={d} />
      ))}
    </svg>
  );
}
