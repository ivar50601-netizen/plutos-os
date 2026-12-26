// Library: updates, what is on this computer, and what was saved for later.
// Updating and removing are questions on the dock, not buttons that change
// anything by themselves.
import type { ComponentChildren } from "preact";
import { Button } from "@plutos/app/components/Button";
import { useStore } from "./state";
import { AppButton, Icon, Quiet, Row, Section, Waiting } from "./parts";
import { type EntryView, GENERIC_ICON, type InstalledApp, isSource, sourceKey, type UpdateView } from "./types";

const entryOf = (a: InstalledApp | UpdateView): EntryView => ({
  source: a.source,
  source_label: a.source_label,
  id: a.id,
  name: a.name,
  summary: "",
  icon: a.icon,
  verified: false,
  size_text: "",
});

export function RemoveButton({ entry }: { entry: Pick<EntryView, "source" | "id" | "name"> }) {
  const { ask, pending, updatingAll } = useStore();
  const { source, id, name } = entry;
  if (!isSource(source)) return null;
  const key = sourceKey(source, id);
  return (
    <Button
      busy={pending !== null || updatingAll}
      aria-label={`Remove ${name}`}
      data-pap-key={`store.remove.${key}`}
      onClick={() => ask(key, "remove", { call: "store_remove", args: { source, id } })}
    >
      Remove
    </Button>
  );
}

function Updates() {
  const { updates, installed } = useStore();
  if (updates === null) return <Quiet>Looking for updates…</Quiet>;
  if ("error" in updates) return <p class="hint">{updates.error}</p>;
  const { apps, unsure } = updates.ok;
  const flathub = installed?.apps.some((a) => a.source === "flatpak") ?? false;
  return (
    <>
      {apps.length > 0 ? (
        <ul class="rows" aria-label="Updates">
          {apps.map((u) => {
            const what = [u.version ? `Version ${u.version}.` : "", u.notes.find((n) => n.kind !== "heading")?.text ?? ""];
            const line = what.filter((w) => w !== "").join(" ");
            return <Row key={sourceKey(u.source, u.id)} entry={entryOf(u)} line={line || "A newer version is ready."} />;
          })}
        </ul>
      ) : null}
      {unsure ? (
        <p class="hint">Some apps couldn't be checked for updates right now.</p>
      ) : apps.length === 0 && flathub ? (
        <p class="hint">Your apps from Flathub are up to date.</p>
      ) : null}
      <p class="hint">Apps from Ubuntu and the Snap Store are updated with the rest of the computer.</p>
    </>
  );
}

const LinkRow = ({ id, name, line, onClick }: { id: string; name: string; line: string; onClick(): void }) => (
  <li class="row">
    <button type="button" class="row-main" data-open={`library.${id}`} data-pap-key={`store.library.${id}`} onClick={onClick}>
      <span class="row-text">
        <span class="row-name">{name}</span>
        <span class="row-sum">{line}</span>
      </span>
    </button>
  </li>
);

export function Library() {
  const { updates, installed, made, go, updateAll, updatingAll, pending } = useStore();
  const count = updates && "ok" in updates ? updates.ok.apps.length : 0;
  const sites = installed ? installed.web_apps.length + installed.ready_apps.filter((a) => a.here).length : 0;
  return (
    <>
      <div class="title-line">
        <h1 tabIndex={-1}>Library</h1>
        {count > 1 ? (
          <Button primary busy={updatingAll || pending !== null} data-pap-key="store.update_all" onClick={updateAll}>
            Update all
          </Button>
        ) : null}
      </div>
      <Section title="Updates">
        <Updates />
      </Section>
      <div class="halves">
        <Section title="On this computer">
          {installed === null ? (
            <Quiet>Getting your apps…</Quiet>
          ) : (
            <>
              {installed.failed.length > 0 ? (
                <p class="note" role="status">
                  Some apps couldn't be listed right now.
                </p>
              ) : null}
              {installed.apps.length > 0 ? (
                <ul class="rows" aria-label="Installed apps">
                  {installed.apps.map((a) => (
                    <Row
                      key={sourceKey(a.source, a.id)}
                      entry={entryOf(a)}
                      line={a.source_label}
                      end={
                        <>
                          <AppButton entry={a} opens />
                          <RemoveButton entry={a} />
                        </>
                      }
                    />
                  ))}
                </ul>
              ) : installed.failed.length === 0 ? (
                <p class="empty">Nothing installed from the store yet.</p>
              ) : null}
            </>
          )}
        </Section>
        <div>
          <Section title="Saved for later">
            {installed && installed.saved.length > 0 ? (
              <ul class="rows" aria-label="Saved for later">
                {installed.saved.map((a) => (
                  <Row key={sourceKey(a.source, a.id)} entry={a} />
                ))}
              </ul>
            ) : (
              <p class="empty">Press Save on an app to keep it here.</p>
            )}
          </Section>
          <Section title="Also yours">
            <ul class="rows" aria-label="Also yours">
              <LinkRow id="made" name="Made for you" line={made === null ? "Apps Plutos made" : count1(made.length, "app", "apps")} onClick={() => go({ kind: "made" })} />
              <LinkRow id="websites" name="Websites" line={installed === null ? "Websites as apps" : count1(sites, "website", "websites")} onClick={() => go({ kind: "websites" })} />
            </ul>
          </Section>
        </div>
      </div>
    </>
  );
}

const count1 = (n: number, one: string, many: string): string => (n === 0 ? "None yet" : `${n} ${n === 1 ? one : many}`);

const Plain = ({ children }: { children: ComponentChildren }) => <span class="row-main static">{children}</span>;

export function MadeApps() {
  const { made, ask, pending, updatingAll } = useStore();
  return (
    <>
      <h1 tabIndex={-1}>Made for you</h1>
      {made === null ? (
        <Quiet>Getting your apps…</Quiet>
      ) : made.length === 0 ? (
        <p class="empty">Apps Plutos makes for you will show up here. Ask Plutos to make one.</p>
      ) : (
        <ul class="rows" aria-label="Apps made for you">
          {made.map((a) => {
            const key = `made:${a.id}`;
            return (
              <li key={a.id} class="row">
                <Plain>
                  <Icon src={GENERIC_ICON} />
                  <span class="row-text">
                    <span class="row-name" dir="auto">
                      {a.name}
                    </span>
                    <span class="row-sum">Made for you</span>
                  </span>
                </Plain>
                <Button
                  busy={pending !== null || updatingAll}
                  aria-label={`Remove ${a.name}`}
                  data-pap-key={`store.remove.${key}`}
                  onClick={() => ask(key, "remove_made", { call: "store_made_remove", args: { id: a.id } })}
                >
                  Remove
                </Button>
                <Waiting id={key} />
              </li>
            );
          })}
        </ul>
      )}
    </>
  );
}
