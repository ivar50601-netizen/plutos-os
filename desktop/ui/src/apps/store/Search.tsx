// One search over Ubuntu, the Snap Store and Flathub (plus apps already
// here). Every row says where it comes from; when the same app is in several
// sources the best-maintained one is the default and the others are offered
// as "Also in" chips.
import { Failed, Notes, Quiet, Row } from "./parts";
import { type Loaded, type SearchReply, sourceKey } from "./types";

export function Search({ query, found, again }: { query: string; found: Loaded<SearchReply>; again(): void }) {
  const s = found && "ok" in found ? found.ok : null;
  return (
    <>
      <h1 tabIndex={-1}>Results for “{query}”</h1>
      {found === null ? <Quiet>Searching…</Quiet> : null}
      {found && "error" in found ? <Failed text={found.error} again={again} /> : null}
      {s ? <Notes reach={s} old={s.message} /> : null}
      {s && s.rows.length === 0 ? (
        <p class="empty" role="status">
          Nothing found. Try another word.
        </p>
      ) : null}
      {s && s.rows.length > 0 ? (
        <ul class="rows" aria-label="Results">
          {s.rows.map((r) => (
            <Row key={sourceKey(r.default.source, r.default.id)} entry={r.default} row={r} meta />
          ))}
        </ul>
      ) : null}
    </>
  );
}
