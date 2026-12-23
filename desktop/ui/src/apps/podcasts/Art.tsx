import { useEffect, useState } from "preact/hooks";
import type { PodcastsShow } from "../../gen/apps/PodcastsShow";

/** A show's picture, or the first letter of its name. */
export function Art({ show, name }: { show: PodcastsShow | undefined; name: string }) {
  const src = show?.art ?? null;
  const [broken, setBroken] = useState(false);
  useEffect(() => setBroken(false), [src]);
  return src === null || broken ? (
    <span class="art" aria-hidden="true">
      {[...name.trim()][0]?.toLocaleUpperCase() ?? ""}
    </span>
  ) : (
    <img class="art" src={src} alt="" loading="lazy" onError={() => setBroken(true)} />
  );
}

const GLYPHS = {
  play: "M8 4.5v15l12-7.5z",
  pause: "M7 5h3.5v14H7zM13.5 5H17v14h-3.5z",
  get: "M11 4h2v8.2l2.8-2.8 1.4 1.4-5.2 5.2-5.2-5.2 1.4-1.4 2.8 2.8zM5 18h14v2H5z",
  stop: "M6.4 5 12 10.6 17.6 5 19 6.4 13.4 12l5.6 5.6-1.4 1.4-5.6-5.6L6.4 19 5 17.6l5.6-5.6L5 6.4z",
  bin: "M9 4h6v2h5v2H4V6h5zM6 9.5h12L17 20H7z",
};

export function Glyph({ of }: { of: keyof typeof GLYPHS }) {
  return (
    <svg viewBox="0 0 24 24" width="18" height="18" fill="currentColor" aria-hidden="true">
      <path d={GLYPHS[of]} />
    </svg>
  );
}
