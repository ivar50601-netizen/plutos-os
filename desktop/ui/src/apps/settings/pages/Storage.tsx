// Storage & Bin: how full the disk is (a bar that is also said in words), the
// drives plugged in, Free up space (a fixed ask to the assistant through the
// dock, which asks first and can undo) and the Bin (its size, and Empty Bin
// after a question in the page). The old desktop's row shows only on a
// converted machine long after the conversion; it has no button until its
// removal exists. All text comes from the computer and is shown as plain text.
import { useCallback, useEffect, useState } from "preact/hooks";
import type { BinEmptyAsk } from "../../../gen/apps/BinEmptyAsk";
import type { BinEmptyDone } from "../../../gen/apps/BinEmptyDone";
import type { BinInfoReply } from "../../../gen/apps/BinInfoReply";
import type { StorageInfoReply } from "../../../gen/apps/StorageInfoReply";
import { appCall } from "@plutos/app/appbridge";
import { useAskFocus } from "./ask";
import "./small.css";

const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

const percent = (used: number, total: number): number =>
  total > 0 ? Math.max(0, Math.min(100, Math.round((used / total) * 100))) : 0;

function Bar({ label, used, total }: { label: string; used: number; total: number }) {
  const p = percent(used, total);
  // The bar is a picture; its meaning is in the text beside it and in its
  // own text alternative.
  return (
    <div
      class="storage-bar"
      role="meter"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={p}
      aria-valuetext={`${p}% full`}
    >
      <div class="storage-fill" style={{ width: `${p}%` }} />
    </div>
  );
}

export function Storage() {
  const [info, setInfo] = useState<StorageInfoReply | null>(null);
  const [bin, setBin] = useState<BinInfoReply | null>(null);
  const [ask, setAsk] = useState<BinEmptyAsk | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const box = useAskFocus(ask !== null);
  const dismiss = () => {
    box.returning();
    setAsk(null);
  };

  const fail = useCallback((e: unknown) => setError(words(e)), []);

  const loadBin = useCallback(
    () => appCall({ call: "storage_bin_info" }).then((r) => setBin(r as BinInfoReply), fail),
    [fail],
  );

  useEffect(() => {
    appCall({ call: "storage_info" }).then((r) => setInfo(r as StorageInfoReply), fail);
    void loadBin();
  }, [fail, loadBin]);

  const freeUp = () => {
    setError(null);
    setNote(null);
    setBusy(true);
    appCall({ call: "storage_free_up" })
      .then(() => setNote("I've asked Plutos to look for things you can free up."), fail)
      .finally(() => setBusy(false));
  };

  const askEmpty = (e: Event) => {
    box.openedBy(e.currentTarget);
    setError(null);
    setNote(null);
    appCall({ call: "storage_bin_empty_request" }).then((r) => {
      const a = r as BinEmptyAsk;
      // An empty Bin has nothing to confirm.
      if (a.count === 0) setNote(a.message);
      else setAsk(a);
    }, fail);
  };

  const confirmEmpty = () => {
    setAsk(null);
    setBusy(true);
    appCall({ call: "storage_bin_empty_confirm" })
      .then((r) => setNote((r as BinEmptyDone).message), fail)
      .finally(() => {
        setBusy(false);
        void loadBin();
      });
  };

  return (
    <main class="small" aria-label="Storage and Bin">
      {error ? (
        <p class="small-error" role="alert">
          {error}
        </p>
      ) : null}
      {note ? (
        <p class="small-note" role="status">
          {note}
        </p>
      ) : null}
      {info ? (
        <section aria-labelledby="storage-disk-h">
          <h2 id="storage-disk-h">Storage</h2>
          {info.total > 0 ? (
            <>
              <Bar label="Disk space used" used={info.used} total={info.total} />
              <p class="small-note" role="status">
                {info.plain_words}
              </p>
            </>
          ) : (
            <p class="small-note">I can't tell how full the disk is.</p>
          )}
          {info.low ? (
            <p class="small-note small-low" role="status">
              {info.low_words}
            </p>
          ) : null}
          <div class="small-buttons">
            <button type="button" class="small-button" disabled={busy} onClick={freeUp}>
              Free up space
            </button>
          </div>
          {info.drives.length > 0 ? (
            <ul class="small-list" aria-label="Drives">
              {info.drives.map((d, i) => (
                <li key={`${i}-${d.label}`} class="small-item">
                  <div class="small-row">
                    <span class="small-name">
                      {d.label}
                      {d.removable ? " (can be removed)" : ""}
                    </span>
                    {d.total > 0 ? (
                      <span class="small-value">
                        {percent(d.used, d.total)}% full
                      </span>
                    ) : null}
                  </div>
                  {d.total > 0 ? <Bar label={`${d.label} space used`} used={d.used} total={d.total} /> : null}
                </li>
              ))}
            </ul>
          ) : null}
          {info.old_desktop ? (
            <div class="small-row">
              <span class="small-name">{info.old_desktop.label}</span>
              {info.old_desktop.can_remove ? (
                <span class="small-value">Plutos will ask first.</span>
              ) : null}
            </div>
          ) : null}
        </section>
      ) : null}
      <section aria-labelledby="storage-bin-h">
        <h2 id="storage-bin-h">Bin</h2>
        {bin ? (
          <>
            <p class="small-note" role="status">
              {bin.size_words}
            </p>
            <p class="small-note">Things in the Bin are deleted by themselves after {bin.auto_delete_days} days.</p>
            <div class="small-buttons">
              <button type="button" class="small-button" disabled={busy || bin.items === 0} onClick={askEmpty}>
                Empty Bin
              </button>
            </div>
          </>
        ) : null}
        {ask ? (
          <div
            class="small-ask"
            role="alertdialog"
            aria-labelledby="bin-ask-h"
            aria-describedby="bin-ask-d"
            onKeyDown={box.escape(dismiss)}
          >
            <p id="bin-ask-h" class="small-ask-h">
              Empty the Bin?
            </p>
            <p id="bin-ask-d" class="small-note">
              {ask.message}
            </p>
            <div class="small-buttons">
              <button type="button" class="small-button" onClick={confirmEmpty}>
                {ask.confirm}
              </button>
              <button type="button" class="small-button" ref={box.cancel} onClick={dismiss}>
                {ask.cancel}
              </button>
            </div>
          </div>
        ) : null}
      </section>
    </main>
  );
}
