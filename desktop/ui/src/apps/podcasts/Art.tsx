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

export function Glyph({ pause }: { pause: boolean }) {
  return (
    <svg viewBox="0 0 24 24" width="18" height="18" fill="currentColor" aria-hidden="true">
      <path d={pause ? "M7 5h3.5v14H7zM13.5 5H17v14h-3.5z" : "M8 4.5v15l12-7.5z"} />
    </svg>
  );
}
