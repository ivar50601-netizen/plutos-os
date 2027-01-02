// What the store's Rust module answers (desktop/apps/store). Every string is
// text to show as text, never markup; icons are `pikko://app/store/…` URLs the
// host serves from its local cache.

export type Source = "apt" | "snap" | "flatpak";

/** A listing's source: a real one, or an app already here. */
export type EntrySource = Source | "made" | "web";

export interface EntryView {
  source: EntrySource;
  source_label: string;
  id: string;
  name: string;
  summary: string;
  icon: string;
  verified: boolean;
  /** Empty when the size isn't known. */
  size_text: string;
}

/** One result: the best-maintained source, and the same app elsewhere. */
export interface RowView {
  default: EntryView;
  others: EntryView[];
}

/** Which sources could not be reached, with the words to show. */
export interface Reach {
  offline: boolean;
  snap_down: boolean;
  failed: string[];
  offline_line: string | null;
  snap_line: string | null;
}

export interface SearchReply extends Reach {
  rows: RowView[];
  /** Set when every source failed; made apps and websites still answered. */
  message?: string;
}

export interface PermissionView {
  words: string;
  level: "strong" | "notice" | "info";
}

/** One of the questions every app is asked (board: PvAppStore), answered. */
export interface AnswerView {
  what: string;
  answer: string;
  level: "strong" | "notice" | "info";
}

export interface DetailView {
  source: Source;
  source_label: string;
  id: string;
  name: string;
  download_text: string;
  installed_text: string;
  /** Strong first. */
  permissions: PermissionView[];
  /** The same questions for every app, answered; shown in place of the
   * lines when there are any. Empty (or absent, from an older host) when the
   * source doesn't say enough. */
  answers?: AnswerView[];
  needs_snap_service: boolean;
  steps: string[];
}

export interface InstalledApp {
  source: Source;
  source_label: string;
  id: string;
  name: string;
  icon: string;
  /** It has a launcher the shell can start. */
  can_open: boolean;
}

/** A piece of an app's own words: a paragraph, a list item or a heading. */
export interface BlockView {
  kind: "text" | "item" | "heading";
  text: string;
}

/** An installed app with a newer version (Flathub's only). */
export interface UpdateView {
  source: Source;
  source_label: string;
  id: string;
  name: string;
  icon: string;
  /** Null when the catalogue here doesn't name it yet. */
  version: string | null;
  notes: BlockView[];
}

export interface UpdatesReply {
  apps: UpdateView[];
  /** A source couldn't be asked, so there may be more. */
  unsure: boolean;
}

/** A picture the host fetched, checked and kept. */
export interface PictureView {
  src: string;
  caption: string;
  width: number;
  height: number;
}

export interface CardView extends EntryView {
  picture: PictureView | null;
}

export interface TodayReply extends Reach {
  old_line: string | null;
  app_of_the_day: CardView | null;
  picks: CardView[];
  /** New versions of popular apps, the newest three. */
  news: EventView[];
  /** The Snap Store's own picks. */
  featured: EntryView[];
}

export interface CategoryReply {
  category: string;
  old_line: string | null;
  /** The first few with a picture; they are in `apps` too. */
  cards: CardView[];
  /** Their newest versions, three at most. */
  news: EventView[];
  apps: EntryView[];
}

/** A new version of an app, in its maker's own words. */
export interface EventView extends CardView {
  version: string;
  /** Its day, at midnight UTC. */
  date_unix: number;
  /** In the last 7 days. */
  week: boolean;
  /** The first point of the notes. */
  line: string;
  notes: BlockView[];
}

/** Apps we put together ourselves; none ship until there is a real one. */
export interface CollectionView {
  title: string;
  line: string;
  apps: EntryView[];
}

export interface EventsReply {
  old_line: string | null;
  /** Newest first. */
  events: EventView[];
  collections: CollectionView[];
}

/** How people rate an app: the average, 1 to 5, and how many did. */
export interface Rating {
  average: number;
  count: number;
}

export type ChartKind = "games" | "apps";

export interface ChartsReply {
  old_line: string | null;
  /** Over the last month. */
  installed: (EntryView & { installs: number })[];
  /** Null when no ratings could be had. */
  rated: (EntryView & { rating: Rating })[] | null;
}

export interface ReleaseView {
  version: string;
  date_unix: number | null;
  notes: BlockView[];
}

/** An app's own page. */
export interface PageView extends EntryView {
  publisher: string | null;
  version: string;
  updated_unix: number | null;
  license: string | null;
  description: BlockView[];
  /** Newest first. */
  releases: ReleaseView[];
  picture_count: number;
  /** The word of its main category, for "You might also like". */
  category: string | null;
}

export interface WebAppView {
  id: string;
  name: string;
  site: string;
}

/** A ready-made web app: a well-known website Plutos has an app for. */
export interface ReadyAppView {
  /** Its app id, which also names its icon. */
  id: string;
  name: string;
  /** Where it opens, and the same as people write it. */
  site: string;
  shown_site: string;
  /** Who runs the website. */
  owner: string;
  /** In the launcher (false once the person removed it). */
  here: boolean;
}

/** The Websites section's two lists. */
export interface WebReply {
  web_apps: WebAppView[];
  ready_apps: ReadyAppView[];
}

export interface InstalledReply extends WebReply {
  apps: InstalledApp[];
  failed: string[];
  /** "Saved for later", newest first. */
  saved: EntryView[];
}

export interface MadeAppView {
  id: string;
  name: string;
}

/** The reply to an install or remove: the question is now on the dock. */
export interface AskReply {
  state: "waiting" | "done";
  message: string;
}

/** How an approval ended (the host's `settled` event). */
export interface Settled {
  action: "install" | "update" | "remove" | "remove_made";
  source: Source | null;
  id: string;
  how: "approved" | "declined" | "expired" | "failed";
  message: string;
  installed?: InstalledReply;
  made?: { apps: MadeAppView[] };
}

export type Tab = "today" | "games" | "apps" | "events" | "charts" | "library";

/** What is open over a tab. */
export type View =
  | { kind: "app"; entry: EntryView; row: RowView | null }
  | { kind: "event"; event: EventView }
  | { kind: "search"; query: string }
  | { kind: "list"; word: string; label: string }
  | { kind: "made" }
  | { kind: "websites" };

/** Something fetched: null while it is on its way. */
export type Loaded<T> = { ok: T } | { error: string } | null;

/** The one question that may be waiting on the dock. */
export interface Pending {
  key: string;
  action: Settled["action"];
  /** True once the host has put the question on the dock. */
  waiting: boolean;
}

// The page isn't told when the OK is given, only how it ended, so these words
// are true both before it and while the download runs.
export function waitingWords(p: Pending): string {
  if (!p.waiting) return "Asking…";
  if (p.action === "install") return "Waiting for your OK in the dock. Then it installs, which can take a few minutes.";
  if (p.action === "update") return "Waiting for your OK in the dock. Then it updates, which can take a few minutes.";
  return "Waiting for your OK in the dock";
}

export const sourceKey = (source: string, id: string): string => `${source}:${id}`;

export const isSource = (s: unknown): s is Source => s === "apt" || s === "snap" || s === "flatpak";

export const GENERIC_ICON = "pikko://app/store/generic.svg";

export const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

/** A version's day. It is written as midnight UTC, so it is read as UTC too:
    in the computer's own time it would be a day early west of Greenwich. */
export const dateText = (unix: number): string =>
  new Date(unix * 1000).toLocaleDateString(undefined, { day: "numeric", month: "long", year: "numeric", timeZone: "UTC" });
export const dayText = (unix: number): string =>
  new Date(unix * 1000).toLocaleDateString(undefined, { day: "numeric", month: "long", timeZone: "UTC" });

/** Some makers write "v2.0"; beside a name or the word "Version" that is 2.0. */
export const plainVersion = (version: string): string => version.replace(/^v(?=\d)/i, "");
