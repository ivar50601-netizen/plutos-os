// Photos (board: PvPhotos): the photos under the month they are from, with the
// groups beside them. The library is
// the Pictures folder, looked through in the background by the host; this page
// asks for groups and 200 photos at a time and draws them. Everything happens
// on this device: there is no face recognition and no cloud. Names and places
// are drawn as text, and the page holds photo numbers, never paths.
import { useCallback, useEffect, useRef, useState } from "preact/hooks";
import { appCall, onHostEvent } from "@plutos/app/appbridge";
import { type AppApi, startApp } from "@plutos/app";
import { followContrast } from "../../lib/a11y";
import { Library, type Pages } from "./Library";
import "./photos.css";
import { type Group, type GroupsReply, type ScanState, words } from "./types";
import { Viewer } from "./Viewer";

type By = "month" | "place";
const POLL_MS = 1500;
const NO_SCAN: ScanState = { running: false, done: 0, total: 0, cancelled: false };

function Photos({ app }: { app: AppApi }) {
  const [by, setBy] = useState<By>("month");
  const [groups, setGroups] = useState<Group[]>([]);
  const [placesOn, setPlacesOn] = useState(true);
  const [group, setGroup] = useState("all");
  const [total, setTotal] = useState(0);
  const [scan, setScan] = useState<ScanState>(NO_SCAN);
  const [generation, setGeneration] = useState(0);
  const [focus, setFocus] = useState(0);
  const [viewing, setViewing] = useState<number | null>(null);
  const [notice, setNotice] = useState<{ text: string; bad: boolean } | null>(null);
  const pages = useRef<Pages>({ get: () => undefined, total: 0, ensure: () => Promise.resolve(), invalidate: () => undefined });
  const wasRunning = useRef(false);

  useEffect(() => {
    app.setTitle("Photos");
  }, [app]);

  const fail = useCallback((text: string) => setNotice({ text, bad: true }), []);

  const loadGroups = useCallback(
    (which: By) => {
      appCall({ call: "photos_groups", args: { by: which } }).then(
        (r) => {
          const reply = r as GroupsReply;
          setGroups(reply.groups);
          setPlacesOn(reply.places_available);
          setScan(reply.scan);
          setTotal((t) => (reply.total > t ? reply.total : t));
        },
        (e: unknown) => fail(words(e)),
      );
    },
    [fail],
  );

  useEffect(() => {
    setGroup("all");
    setFocus(0);
    loadGroups(by);
  }, [by, loadGroups]);

  // While the host looks through the folder, ask how far it has got (a list of
  // none is a cheap question) and bring in what it has found.
  useEffect(() => {
    if (!scan.running && !wasRunning.current) return;
    const t = setInterval(() => {
      appCall({ call: "photos_list", args: { group: "all", offset: 0, limit: 0 } }).then(
        (r) => {
          const reply = r as { total: number; scan: ScanState };
          setScan(reply.scan);
          if (reply.scan.running) {
            wasRunning.current = true;
            setGeneration((g) => g + 1);
          } else if (wasRunning.current) {
            wasRunning.current = false;
            setGeneration((g) => g + 1);
            loadGroups(by);
          }
        },
        () => undefined,
      );
    }, POLL_MS);
    return () => clearInterval(t);
  }, [scan.running, by, loadGroups]);

  const cancel = () => {
    appCall({ call: "photos_scan_cancel" }).then(
      (r) => setScan(r as ScanState),
      (e: unknown) => fail(words(e)),
    );
  };
  const again = () => {
    wasRunning.current = true;
    appCall({ call: "photos_rescan" }).then(
      (r) => setScan(r as ScanState),
      (e: unknown) => fail(words(e)),
    );
  };

  const onDeleted = (name: string) => {
    setNotice({ text: `${name} is in the Bin. To get it back, open the Bin in Files.`, bad: false });
    pages.current.invalidate();
    loadGroups(by);
    setViewing((v) => {
      if (v === null) return null;
      // stay on the photo that slid into this place, or go back when it was the last
      return pages.current.total - 1 <= 0 ? null : Math.min(v, pages.current.total - 2);
    });
  };

  const onSaved = (name: string) => {
    setNotice({ text: `Saved as ${name}.`, bad: false });
    wasRunning.current = true;
    setScan((s) => ({ ...s, running: true }));
  };

  const place = by === "place";
  return (
    <div class="photos">
      {notice && viewing === null ? (
        <p class="ph-notice" data-bad={notice.bad ? "true" : "false"} role={notice.bad ? "alert" : "status"}>
          <span dir="auto">{notice.text}</span>
          <button type="button" class="ph-key" onClick={() => setNotice(null)}>
            OK
          </button>
        </p>
      ) : null}
      {scan.running ? (
        <p class="ph-scan" role="status">
          <span>
            {scan.total > 0 ? `Looking through ${scan.total.toLocaleString()} photos…` : "Looking for photos…"}
          </span>
          <button type="button" class="ph-key" onClick={cancel}>
            Cancel
          </button>
        </p>
      ) : scan.cancelled ? (
        <p class="ph-scan" role="status">
          <span>Stopped. The photos found so far are here.</span>
          <button type="button" class="ph-key" onClick={again}>
            Look again
          </button>
        </p>
      ) : null}
      <div class="ph-body" hidden={viewing !== null}>
        <nav class="ph-groups" aria-label="Groups">
          <div class="ph-by" role="radiogroup" aria-label="Group photos by">
            {(["month", "place"] as const).map((b) => (
              <button key={b} type="button" role="radio" class="ph-key" aria-checked={by === b} onClick={() => setBy(b)}>
                {b === "month" ? "By month" : "By place"}
              </button>
            ))}
          </div>
          <button type="button" class="ph-group" aria-current={group === "all"} onClick={() => setGroup("all")}>
            <span>All photos</span>
          </button>
          {place && !placesOn ? <p class="ph-hint">Place names aren't installed on this computer.</p> : null}
          {place && placesOn && groups.length === 0 ? (
            <p class="ph-hint">No photos with a place yet. Photos need GPS to be grouped by place.</p>
          ) : null}
          {groups.map((g) => (
            <button
              key={g.key}
              type="button"
              class="ph-group"
              aria-current={group === g.key}
              onClick={() => {
                setGroup(g.key);
                setFocus(0);
              }}
            >
              <img src={g.cover_thumb} alt="" width={32} height={32} />
              <span dir="auto">{g.title}</span>
              <span class="ph-n">{g.count.toLocaleString()}</span>
            </button>
          ))}
          <p class="ph-device">Edits happen on this device</p>
        </nav>
        <div class="ph-main">
          <Library
            group={group}
            heading={group !== "all" ? (groups.find((g) => g.key === group)?.title ?? "") : place ? "All photos" : null}
            generation={generation}
            focusIndex={focus}
            onOpen={setViewing}
            onFocusIndex={setFocus}
            onTotal={setTotal}
            pagesRef={pages}
            onError={fail}
          />
          {total === 0 && !scan.running ? (
            <p class="ph-empty">No photos yet. Photos in your Pictures folder show up here, and so do the ones the Camera takes.</p>
          ) : null}
        </div>
      </div>
      {viewing !== null ? (
        <Viewer
          index={viewing}
          pages={pages.current}
          onIndex={(i) => {
            setViewing(i);
            setFocus(i);
          }}
          onClose={() => setViewing(null)}
          onDeleted={onDeleted}
          onSaved={onSaved}
        />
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
startApp((app) => <Photos app={app} />, { look: "light" });
