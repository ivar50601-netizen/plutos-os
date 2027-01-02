// One slide, drawn at any size. Everything is text nodes (never HTML), and the
// type scales with the slide's own width (`cqw`), so a thumbnail, the editor's
// preview, the slideshow and the presenter view all show the same layout.
import type { Run } from "../docs/schema";
import { assetUrl, PALETTE, runsText, type Slide, type Theme } from "./types";

function Runs({ runs }: { runs: Run[] }) {
  return (
    <>
      {runs.map((r, i) => (
        <span
          key={i}
          style={{
            fontWeight: r.bold ? 700 : undefined,
            fontStyle: r.italic ? "italic" : undefined,
            textDecoration: r.underline ? "underline" : undefined,
          }}
        >
          {r.text}
        </span>
      ))}
    </>
  );
}

function Bullets({ items }: { items: Run[][] }) {
  return (
    <ul class="slide-list">
      {items.map((p, i) => (
        <li key={i}>
          <Runs runs={p} />
        </li>
      ))}
    </ul>
  );
}

/** Each line of a subtitle on a line of its own, an empty one too. */
function Lines({ items }: { items: Run[][] }) {
  return (
    <>
      {items.map((p, i) => (
        <p key={i}>{runsText(p) === "" ? <br /> : <Runs runs={p} />}</p>
      ))}
    </>
  );
}

/**
 * `readable` is for the slide being shown (a slideshow, the presenter's current
 * slide): a group a screen reader can go into, to read the title and points.
 * Without it the slide is one labelled picture, as a thumbnail should be.
 */
export function SlideView({ slide, theme, label, readable }: { slide: Slide; theme: Theme; label?: string; readable?: boolean }) {
  const c = PALETTE[theme];
  const style = { background: c.bg, color: c.ink, "--accent": c.accent } as Record<string, string>;
  const title = slide.title.length > 0 ? <Runs runs={slide.title} /> : null;
  return (
    <div class="slide-frame" role={readable ? "group" : "img"} aria-label={label ?? (runsText(slide.title) || "Empty slide")}>
      <div class={`slide slide-${slide.layout.toLowerCase()}`} style={style}>
        {slide.layout === "Title" && (
          <>
            <h1 class="slide-title">{title}</h1>
            <div class="slide-sub">
              <Lines items={slide.body} />
            </div>
          </>
        )}
        {slide.layout === "Section" && <h1 class="slide-title">{title}</h1>}
        {slide.layout === "TitleBody" && (
          <>
            <h2 class="slide-head">{title}</h2>
            <Bullets items={slide.body} />
          </>
        )}
        {slide.layout === "TwoColumn" && (
          <>
            <h2 class="slide-head">{title}</h2>
            <div class="slide-cols">
              <Bullets items={slide.body} />
              <Bullets items={slide.right} />
            </div>
          </>
        )}
        {slide.layout === "Picture" && (
          <>
            <h2 class="slide-head">{title}</h2>
            {slide.image ? <img class="slide-img" src={assetUrl(slide.image)} alt="" /> : <div class="slide-img slide-img-empty" />}
          </>
        )}
      </div>
    </div>
  );
}
