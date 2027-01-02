// Today: Flathub's app of the day and this week's picks, apps like the ones
// here (chosen on this computer), and the Snap Store's own picks. A part with
// nothing in it isn't shown, and no app is picked twice.
import { useStore } from "./state";
import { Card, Failed, Icon, News, Notes, Quiet, Row, Rows, Section } from "./parts";
import { type CardView, sourceKey } from "./types";

/** "Picked for you" is a few apps not shown above it, or nothing. */
const PICKED_MIN = 3;
const PICKED_SHOWN = 6;

/** A picture with the app's row under it. The row is the way in for the
    keyboard and a screen reader; the picture is a second one for the mouse. */
function Pick({ card }: { card: CardView }) {
  const { open } = useStore();
  return (
    <div class="pick">
      <button type="button" class="pick-pic" tabIndex={-1} aria-hidden="true" onClick={() => open(card)}>
        {card.picture ? <img src={card.picture.src} alt="" /> : <Icon src={card.icon} />}
      </button>
      <ul class="rows">
        <Row entry={card} />
      </ul>
    </div>
  );
}

export function Today() {
  const { ready, today, picked, loadToday } = useStore();
  const date = new Date().toLocaleDateString(undefined, { weekday: "long", day: "numeric", month: "long" });
  const t = today && "ok" in today ? today.ok : null;
  const first = t?.app_of_the_day ?? null;
  // Beside the app of the day there is room for two.
  const beside = first ? (t?.picks ?? []).slice(0, 2) : [];
  const rest = (t?.picks ?? []).slice(beside.length);
  const news = t?.news ?? [];
  const shown = new Set([...(first ? [first] : []), ...(t?.picks ?? []), ...news].map((a) => sourceKey(a.source, a.id)));
  // Not before the rest of the page is known: rows would come and go.
  const mine = today === null ? [] : picked.filter((a) => !shown.has(sourceKey(a.source, a.id))).slice(0, PICKED_SHOWN);
  return (
    <>
      <h1 tabIndex={-1}>{date}</h1>
      {ready && today === null ? <Quiet>Getting today's apps…</Quiet> : null}
      {today && "error" in today ? <Failed text={today.error} again={loadToday} /> : null}
      {t ? <Notes reach={t} old={t.old_line} /> : null}
      {first ? (
        <div class={beside.length > 0 ? "hero" : "hero alone"}>
          <Card card={first} label="App of the day" big />
          {beside.map((c) => (
            <Card key={sourceKey(c.source, c.id)} card={c} label="This week's pick" />
          ))}
        </div>
      ) : null}
      {rest.length > 0 ? (
        <Section title={beside.length > 0 ? "More picks this week" : "This week's picks"}>
          <div class="picks">
            {rest.map((c) => (
              <Pick key={sourceKey(c.source, c.id)} card={c} />
            ))}
          </div>
        </Section>
      ) : null}
      <News events={news} also={new Set([...rest, ...(t?.featured ?? [])].map((a) => sourceKey(a.source, a.id)))} />
      {mine.length >= PICKED_MIN ? (
        <Section title="Picked for you">
          <Rows label="Picked for you" apps={mine} />
          <p class="hint">Picked on this computer from the apps you have. The list is never sent anywhere.</p>
        </Section>
      ) : null}
      {t && t.featured.length > 0 ? (
        <Section title="From the Snap Store">
          <Rows label="From the Snap Store" apps={t.featured} />
        </Section>
      ) : null}
      {t && !first && rest.length === 0 && news.length === 0 && t.featured.length === 0 ? <p class="empty">Nothing to show today.</p> : null}
    </>
  );
}
