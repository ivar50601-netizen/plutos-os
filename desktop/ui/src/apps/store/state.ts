// What every part of the store can see and do; index.tsx holds it.
import { createContext } from "preact";
import { useContext } from "preact/hooks";
import type { AppCall } from "../../gen/apps/AppCall";
import type {
  CategoryReply,
  ChartKind,
  ChartsReply,
  EntryView,
  EventsReply,
  InstalledApp,
  InstalledReply,
  Loaded,
  MadeAppView,
  Pending,
  RowView,
  Settled,
  Source,
  Tab,
  TodayReply,
  UpdatesReply,
  UpdateView,
  View,
  WebReply,
} from "./types";

export interface StoreState {
  /** The app list is ready (or couldn't be made ready). */
  ready: boolean;
  pending: Pending | null;
  installed: InstalledReply | null;
  /** The installed apps and those with a newer version, by `source:id`. */
  here: Map<string, InstalledApp>;
  newer: Map<string, UpdateView>;
  updates: Loaded<UpdatesReply>;
  today: Loaded<TodayReply>;
  picked: EntryView[];
  lists: Record<string, Loaded<CategoryReply>>;
  charts: Partial<Record<ChartKind, Loaded<ChartsReply>>>;
  events: Loaded<EventsReply>;
  /** The chart that is shown. */
  chart: ChartKind;
  made: MadeAppView[] | null;
  saved: Set<string>;
  /** Update all is working through its list. */
  updatingAll: boolean;

  /** Puts a question on the dock; one at a time. */
  ask(key: string, action: Settled["action"], call: AppCall): void;
  updateAll(): void;
  loadToday(): void;
  /** Fetches a list once; `again` asks even if there is an answer. */
  loadList(word: string, again?: boolean): void;
  loadCharts(kind: ChartKind, again?: boolean): void;
  loadEvents(again?: boolean): void;
  /** Goes to a tab from a link on the page. */
  show(tab: Tab): void;
  setChart(kind: ChartKind): void;
  launch(source: Source, id: string): void;
  save(entry: EntryView, on: boolean): void;
  /** Opens an app's page; an app already here opens where it lives. */
  open(entry: EntryView, row?: RowView | null): void;
  go(view: View): void;
  back(): void;
  setWeb(lists: WebReply): void;
}

export const StoreContext = createContext<StoreState | null>(null);

export function useStore(): StoreState {
  const s = useContext(StoreContext);
  if (s === null) throw new Error("no store");
  return s;
}
