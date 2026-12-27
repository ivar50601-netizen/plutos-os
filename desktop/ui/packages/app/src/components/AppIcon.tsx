// An app's icon, the same in the dock, the Apps grid and the command bar.
// Pikko's built-in apps have drawn icons (src/lib/appicons, the files
// pikko-apps also installs for their .desktop entries); any other app keeps a
// tile with its first letter on a colour picked from its name.
//
// The icons are rendered as Preact elements from a generated tree, never as
// markup. Their gradient and filter ids are prefixed per rendered icon, so
// several on one page never point at each other's.
import { h, type VNode } from "preact";
import { useId } from "preact/hooks";
import "../../../../src/lib/appicon.css";
import { APP_ICONS, type IconNode } from "../../../../src/lib/appicons/icons.gen";

export const TONES = ["sky", "coral", "peach", "mist"] as const;
export type Tone = (typeof TONES)[number];

/** A name's letter tile: its first character, and a colour from the name. */
export function letterTile(name: string): { letter: string; tone: Tone } {
  const first = new Intl.Segmenter(undefined, { granularity: "grapheme" }).segment(name)[Symbol.iterator]().next();
  const letter = first.done ? "?" : first.value.segment.toLocaleUpperCase();
  let h = 0;
  for (const c of name) h = (h * 31 + (c.codePointAt(0) ?? 0)) >>> 0;
  return { letter, tone: TONES[h % TONES.length]! };
}

/** The built-in apps by the name their .desktop entry gives them, for the
 * places that only know a name (command bar results, windows). */
const BUILTIN_NAMES: Readonly<Record<string, string>> = {
  "App store": "org.pikkoos.AppStore",
  Calculator: "org.pikkoos.Calculator",
  Calendar: "org.pikkoos.Calendar",
  Camera: "org.pikkoos.Camera",
  Clock: "org.pikkoos.Clock",
  Contacts: "org.pikkoos.Contacts",
  Files: "org.pikkoos.Files",
  Music: "org.pikkoos.Music",
  Notes: "org.pikkoos.Notes",
  Office: "org.pikkoos.Office",
  Photos: "org.pikkoos.Photos",
  "Plutos Browser": "org.pikkoos.Browser",
  Settings: "org.pikkoos.Settings",
  Terminal: "org.pikkoos.Terminal",
  "Text editor": "org.pikkoos.Editor",
  "Video player": "org.pikkoos.Video",
  Viewer: "org.pikkoos.Viewer",
};

/** Docs, Sheets and Slides are the one Office app now; their old desktop ids
 * (still installed as hidden aliases, and in older pins) draw Office's icon,
 * so the three old drawings are nowhere to be seen. */
const OFFICE_ALIASES = new Set(["org.pikkoos.Docs", "org.pikkoos.Sheets", "org.pikkoos.Slides"]);

/** Which drawn icon an app has: by desktop id (`org.pikkoos.Files.desktop`,
 * or an app id `org.pikkoos.Files`), else by a built-in app's name; null
 * when it has none. */
export function appIconKey(desktopId: string | null | undefined, name?: string): string | null {
  const stem = desktopId?.replace(/\.desktop$/, "");
  if (stem && OFFICE_ALIASES.has(stem)) return "org.pikkoos.Office";
  if (stem && Object.hasOwn(APP_ICONS, stem)) return stem;
  if (name !== undefined) {
    if (Object.hasOwn(BUILTIN_NAMES, name)) return BUILTIN_NAMES[name]!;
    if (Object.hasOwn(APP_ICONS, name)) return name;
  }
  return null;
}

/** `url(#x)` in any attribute, and `#x` in an href, pointed at this icon's
 * own ids (a colour such as `#FFFFFF` is left alone). */
function local(name: string, value: string, prefix: string): string {
  const v = value.replace(/url\(#([\w-]+)\)/g, `url(#${prefix}$1)`);
  return name === "href" ? v.replace(/^#([\w-]+)$/, `#${prefix}$1`) : v;
}

function build(node: IconNode, prefix: string, key?: number, extra?: Record<string, string>): VNode {
  const [tag, attrs, children] = node;
  const props: Record<string, string | number | undefined> = { key, ...extra };
  for (const [k, v] of Object.entries(attrs)) {
    // An icon's attributes never override what this file adds.
    if (extra && Object.hasOwn(extra, k)) continue;
    props[k] = k === "id" ? `${prefix}${v}` : local(k, v, prefix);
  }
  return h(tag, props, ...children.map((c, i) => build(c, prefix, i)));
}

/** The drawn icon `key` (from appIconKey) as an <svg>. */
export function AppArt({ icon }: { icon: string }) {
  // useId's value is unique on the page; ids keep to letters, digits and -.
  const prefix = `ai${useId().replace(/[^\w-]/g, "")}-`;
  const tree = APP_ICONS[icon];
  if (!tree) return null;
  return build(tree, prefix, undefined, { "aria-hidden": "true", focusable: "false" });
}

interface Props {
  /** The surface's own class for the tile (its size and shape). */
  class: string;
  /** The app's name: the letter tile's letter and colour. */
  name: string;
  /** Its drawn icon (appIconKey), if it has one. */
  icon: string | null;
}

/** The tile: a drawn icon when the app has one, else its letter. */
export function AppIcon({ class: cls, name, icon }: Props) {
  if (icon !== null && Object.hasOwn(APP_ICONS, icon)) {
    return (
      <span class={`${cls} art`} aria-hidden="true">
        <AppArt icon={icon} />
      </span>
    );
  }
  const t = letterTile(name);
  return (
    <span class={`${cls} ${t.tone}`} aria-hidden="true">
      {t.letter}
    </span>
  );
}
