// Music (board: PvMusic). The pages are in the middle at the top; looking through the Music
// folder again is under "More". Local files in the Music folder only: no
// streaming and no accounts. The engine lives in the host process, so playback carries on
// while this window is hidden (the page is gone then and comes back asking where things are).
// Mixes are made on this device. Nothing here is sent anywhere.
import { useCallback, useEffect, useRef, useState } from "preact/hooks";
import { appCall, onHostEvent } from "@plutos/app/appbridge";
import { type AppApi, startApp } from "@plutos/app";
import { followContrast } from "../../lib/a11y";
import { MoreMenu } from "../../lib/MoreMenu";
import { Library } from "./Library";
import { Mixes } from "./Mixes";
import { NowPlaying } from "./NowPlaying";
import "./music.css";
import { NO_PLAYER, type PlayerState, words } from "./types";

type Tab = "mixes" | "library" | "now";
const TABS: { id: Tab; label: string }[] = [
  { id: "mixes", label: "Mixes" },
  { id: "library", label: "Library" },
  { id: "now", label: "Now playing" },
];
const POLL_MS = 1000;

function Music({ app }: { app: AppApi }) {
  const [tab, setTab] = useState<Tab>("mixes");
  const [player, setPlayer] = useState<PlayerState>(NO_PLAYER);
  const [dragging, setDragging] = useState<number | null>(null);
  const [generation, setGeneration] = useState(0);
  const [notice, setNotice] = useState<string | null>(null);
  const wasScanning = useRef(false);

  useEffect(() => {
    app.setTitle("Music");
  }, [app]);

  const fail = useCallback((text: string) => setNotice(text), []);
  const onPlayer = useCallback((s: PlayerState) => {
    setNotice(null);
    setPlayer(s);
  }, []);

  // Ask where playback has got to; bring in what a scan has found when it ends.
  useEffect(() => {
    const ask = () =>
      appCall({ call: "music_queue" }).then(
        (r) => {
          const s = r as PlayerState;
          setPlayer(s);
          if (s.scan.running) wasScanning.current = true;
          else if (wasScanning.current) {
            wasScanning.current = false;
            setGeneration((g) => g + 1);
          }
        },
        () => undefined,
      );
    ask();
    const t = setInterval(ask, POLL_MS);
    return () => clearInterval(t);
  }, []);

  const rescan = () => {
    wasScanning.current = true;
    appCall({ call: "music_rescan" }).then(
      () => setPlayer((p) => ({ ...p, scan: { ...p.scan, running: true } })),
      (e: unknown) => fail(words(e)),
    );
  };

  const onKeys = (e: KeyboardEvent) => {
    const at = TABS.findIndex((t) => t.id === tab);
    const to = e.key === "ArrowRight" ? at + 1 : e.key === "ArrowLeft" ? at - 1 : null;
    if (to === null) return;
    e.preventDefault();
    const next = TABS[(to + TABS.length) % TABS.length]?.id ?? tab;
    setTab(next);
    document.getElementById(`mu-tab-${next}`)?.focus();
  };

  return (
    <div class="music">
      <div class="mu-bar">
        <div class="mu-tabs" role="tablist" aria-label="Music" onKeyDown={onKeys}>
          {TABS.map((t) => (
            <button
              key={t.id}
              id={`mu-tab-${t.id}`}
              type="button"
              role="tab"
              class="mu-key"
              aria-selected={tab === t.id}
              aria-controls="mu-panel"
              tabIndex={tab === t.id ? 0 : -1}
              onClick={() => setTab(t.id)}
            >
              {t.label}
            </button>
          ))}
        </div>
        <span class="mu-device">On this device only</span>
        <MoreMenu
          id="music-more"
          label="More"
          busy={player.scan.running}
          items={[{ label: "Look through the Music folder again", onSelect: rescan }]}
        />
      </div>
      {notice ? (
        <p class="mu-notice" role="alert">
          <span dir="auto">{notice}</span>
          <button type="button" class="mu-key" onClick={() => setNotice(null)}>
            OK
          </button>
        </p>
      ) : null}
      {player.scan.running ? (
        <p class="mu-scan" role="status">
          {player.scan.seen > 0 ? `Looking through ${player.scan.seen.toLocaleString()} songs…` : "Looking for music…"}
        </p>
      ) : null}
      <div class="mu-panel" id="mu-panel" role="tabpanel" aria-labelledby={`mu-tab-${tab}`}>
        {tab === "mixes" ? <Mixes generation={generation} onPlayer={onPlayer} onError={fail} /> : null}
        {tab === "library" ? (
          <Library generation={generation} nowId={player.now?.id ?? null} onPlayer={onPlayer} onError={fail} />
        ) : null}
        {tab === "now" ? (
          <NowPlaying player={player} dragging={dragging} onDrag={setDragging} onPlayer={onPlayer} onError={fail} />
        ) : null}
      </div>
      {tab !== "now" && player.now ? (
        <button type="button" class="mu-mini" onClick={() => setTab("now")} aria-label="Open now playing">
          <span class="mu-mini-state">{player.status === "playing" ? "Playing" : "Paused"}</span>
          <span class="mu-song-title" dir="auto">
            {player.now.title}
          </span>
          <span class="mu-song-sub" dir="auto">
            {player.now.artist}
          </span>
        </button>
      ) : null}
    </div>
  );
}

// High contrast (hc.css) when the system asks for it, or when the host says
// {"event":"contrast","data":{"high":true}}, as Files does.
const contrast = followContrast();
onHostEvent((e) => {
  const event = e as { event?: unknown; data?: { high?: unknown } } | null;
  if (event?.event === "contrast") contrast(event.data?.high === true);
});
startApp((app) => <Music app={app} />, { look: "light" });
