// Events: new versions of Flathub's most installed apps and games, in their
// makers' own words, and our own collections (none until there is a real one).
// A version has a day it came out and nothing else: no end, nothing to count
// down to, and nothing to be reminded of.
import { useEffect } from "preact/hooks";
import { Blocks, Card, Day, EventRows, eventTitle, Failed, Notes, Quiet, Row, Rows, Section } from "./parts";
import { useStore } from "./state";
import { dateText, type EventView, sourceKey } from "./types";

/** Pictures with the app under each; the ones without a picture are rows. */
function Group({ title, events }: { title: string; events: EventView[] }) {
  if (events.length === 0) return null;
  const cards = events.filter((e) => e.picture !== null);
  const rows = events.filter((e) => e.picture === null);
  return (
    <Section title={title}>
      {cards.length > 0 ? (
        <ul class="picks" aria-label={`${title}, with pictures`}>
          {cards.map((e) => (
            <li key={sourceKey(e.source, e.id)} class="pick">
              <Card card={e} label="New version" event={e} />
              <ul class="rows">
                <Row entry={e} place="event." />
              </ul>
            </li>
          ))}
        </ul>
      ) : null}
      {rows.length > 0 ? <EventRows label={title} events={rows} /> : null}
    </Section>
  );
}

export function Events() {
  const { ready, events, loadEvents } = useStore();
  useEffect(() => {
    if (ready) loadEvents();
  }, [ready]);
  const e = events && "ok" in events ? events.ok : null;
  return (
    <>
      <h1 tabIndex={-1}>Events</h1>
      {ready && events === null ? <Quiet>Getting the events…</Quiet> : null}
      {events && "error" in events ? <Failed text={events.error} again={() => loadEvents(true)} /> : null}
      {e ? <Notes old={e.old_line} /> : null}
      {e && e.events.length === 0 && e.collections.length === 0 ? <p class="empty">No news from the last 30 days.</p> : null}
      <Group title="Last 7 days" events={e?.events.filter((v) => v.week) ?? []} />
      <Group title="8 to 30 days ago" events={e?.events.filter((v) => !v.week) ?? []} />
      {e && e.events.length > 0 ? <p class="hint">New versions of Flathub's most installed apps and games, in their makers' own words.</p> : null}
      {e?.collections.map((c) => (
        <Section key={c.title} title={c.title}>
          {c.line !== "" ? <p class="hint">{c.line}</p> : null}
          <Rows label={c.title} apps={c.apps} />
        </Section>
      ))}
    </>
  );
}

/** One new version: its picture, all its notes, and the app. */
export function EventPage({ event }: { event: EventView }) {
  return (
    <>
      <div class="card big event-top">
        {event.picture ? <img class="card-pic" src={event.picture.src} alt="" /> : null}
        <Day text={dateText(event.date_unix)} />
        <div class="card-words">
          <span class="card-label">New version</span>
          <h1 class="card-name" tabIndex={-1} dir="auto">
            {eventTitle(event)}
          </h1>
        </div>
      </div>
      <div class="halves">
        <Section title="What's new">
          <Blocks blocks={event.notes} />
        </Section>
        <Section title="The app">
          <ul class="rows">
            <Row entry={event} />
          </ul>
        </Section>
      </div>
    </>
  );
}
