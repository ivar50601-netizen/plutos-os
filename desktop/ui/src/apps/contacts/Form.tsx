// The form a person is added or changed in.
import { useRef, useState } from "preact/hooks";
import type { ContactAddress } from "../../gen/apps/ContactAddress";
import type { ContactEntry } from "../../gen/apps/ContactEntry";
import type { ContactForm } from "../../gen/apps/ContactForm";
import type { ContactKind } from "../../gen/apps/ContactKind";
import { Button } from "@plutos/app/components/Button";
import { MONTHS } from "./Person";

const MAX_LINE = 300;
/** A longer note would not fit in a message to the host. */
export const MAX_NOTE = 8000;

const KIND: Record<Exclude<ContactKind, "own">, string> = { mobile: "Mobile", home: "Home", work: "Work", other: "Other" };

const LISTS = [
  { at: "phones", title: "Phone numbers", one: "phone number", mode: "tel", kinds: ["mobile", "home", "work", "other"] },
  { at: "emails", title: "Email addresses", one: "email address", mode: "email", kinds: ["home", "work", "other"] },
  { at: "links", title: "Web addresses", one: "web address", mode: "url", kinds: ["home", "work", "other"] },
] as const;

const entry = (kind: ContactKind): ContactEntry => ({ at: null, kind, label: "", value: "" });
const address = (): ContactAddress => ({ at: null, kind: "home", label: "", street: "", city: "", region: "", postcode: "", country: "" });

export const blank = (): ContactForm => ({
  id: null,
  first: "",
  last: "",
  shown: "",
  company: "",
  title: "",
  phones: [],
  emails: [],
  links: [],
  addresses: [],
  birthday: { day: 0, month: 0, year: "" },
  note: "",
});

/** What was typed, without the lines that are still empty. */
function filled(f: ContactForm): string {
  const lines = (all: ContactEntry[]) => all.filter((e) => e.value.trim() !== "");
  const places = f.addresses.filter((a) => [a.street, a.city, a.region, a.postcode, a.country].some((s) => s.trim() !== ""));
  return JSON.stringify({ ...f, phones: lines(f.phones), emails: lines(f.emails), links: lines(f.links), addresses: places });
}

export const changed = (form: ContactForm, was: ContactForm): boolean => filled(form) !== filled(was);

/** `form` as the host gets it: with its note only when that is another one. */
export const lean = (form: ContactForm, was: ContactForm): ContactForm => ({ ...form, note: form.note === was.note ? null : form.note });

interface KindProps {
  of: ContactEntry | ContactAddress;
  name: string;
  kinds: readonly ContactKind[];
  locked: boolean;
  onChange(kind: ContactKind): void;
}

function KindOf({ of, name, kinds, locked, onChange }: KindProps) {
  // One it came with stays there to go back to.
  const all = kinds.includes(of.kind) || of.kind === "own" ? kinds : [of.kind, ...kinds];
  return (
    <select class="field" aria-label={`Kind of ${name}`} disabled={locked} value={of.kind} onChange={(e) => onChange(e.currentTarget.value as ContactKind)}>
      {of.label !== "" && <option value="own">{of.label}</option>}
      {all.map((k) => (k === "own" ? null : <option key={k} value={k}>{KIND[k]}</option>))}
    </select>
  );
}

interface TextProps {
  label: string;
  id?: string;
  value: string;
  locked: boolean;
  onType(value: string): void;
}

function Text({ label, id, value, locked, onType }: TextProps) {
  return (
    <label class="labelled">
      <span>{label}</span>
      <input
        id={id}
        class="field"
        type="text"
        dir="auto"
        autocomplete="off"
        spellcheck={false}
        maxLength={MAX_LINE}
        readOnly={locked}
        value={value}
        onInput={(e) => onType(e.currentTarget.value)}
      />
    </label>
  );
}

interface Props {
  title: string;
  start: ContactForm;
  /** Why the form is open, when nobody asked for it just now. */
  hint: string | null;
  error: string | null;
  /** It is being saved. */
  locked: boolean;
  onType(form: ContactForm): void;
  onSave(form: ContactForm): void;
  onCancel(): void;
}

export function Form({ title, start, hint, error, locked, onType, onSave, onCancel }: Props) {
  const [form, setForm] = useState<ContactForm>(() => ({
    ...start,
    phones: start.phones.length > 0 ? start.phones : [entry("mobile")],
    emails: start.emails.length > 0 ? start.emails : [entry("other")],
  }));
  const [ownName] = useState(start.shown !== "");
  const el = useRef<HTMLFormElement>(null);

  const change = (part: Partial<ContactForm>) => {
    if (locked) return;
    const next = { ...form, ...part };
    setForm(next);
    onType(next);
  };
  const focus = (id: string) => requestAnimationFrame(() => el.current?.querySelector<HTMLElement>(`#${id}`)?.focus());

  const longNote = (start.note ?? "").length > MAX_NOTE;
  const { day, month, year } = form.birthday;
  const birthday = (part: Partial<ContactForm["birthday"]>) => change({ birthday: { ...form.birthday, ...part } });
  const setAddress = (i: number, part: Partial<ContactAddress>) =>
    change({ addresses: form.addresses.map((a, j) => (j === i ? { ...a, ...part } : a)) });

  return (
    <form
      ref={el}
      class="pane"
      noValidate
      aria-labelledby="form-title"
      onSubmit={(e) => {
        e.preventDefault();
        onSave(form);
      }}
    >
      <header class="bar">
        <h2 id="form-title" dir="auto">
          {title}
        </h2>
        <Button id="save" primary submit>
          Save
        </Button>
        <Button onClick={onCancel}>Cancel</Button>
      </header>
      {hint !== null && (
        <p class="hint" role="status">
          {hint}
        </p>
      )}
      {error !== null && (
        <p class="error" role="alert">
          {error}
        </p>
      )}
      <div class="scroll">
        <div class="pair">
          <Text locked={locked} id="first-name" label="First name" value={form.first} onType={(first) => change({ first })} />
          <Text locked={locked} label="Last name" value={form.last} onType={(last) => change({ last })} />
          {ownName && <Text locked={locked} label="Shown as" value={form.shown} onType={(shown) => change({ shown })} />}
        </div>
        <div class="pair">
          <Text locked={locked} label="Company" value={form.company} onType={(company) => change({ company })} />
          <Text locked={locked} label="Job title" value={form.title} onType={(t) => change({ title: t })} />
        </div>

        {LISTS.map((list) => {
          const all = form[list.at];
          const set = (next: ContactEntry[]) => change({ [list.at]: next });
          return (
            <fieldset key={list.at} class="group">
              <legend>{list.title}</legend>
              {all.map((e, i) => {
                const name = `${list.one} ${i + 1}`;
                const put = (part: Partial<ContactEntry>) => set(all.map((x, j) => (j === i ? { ...x, ...part } : x)));
                return (
                  <div key={i} class="line">
                    <KindOf of={e} name={name} kinds={list.kinds} locked={locked} onChange={(kind) => put({ kind })} />
                    <input
                      id={`${list.at}-${i}`}
                      class="field"
                      type="text"
                      inputMode={list.mode}
                      dir="auto"
                      aria-label={name.charAt(0).toUpperCase() + name.slice(1)}
                      autocomplete="off"
                      spellcheck={false}
                      maxLength={MAX_LINE}
                      readOnly={locked}
                      value={e.value}
                      onInput={(ev) => put({ value: ev.currentTarget.value })}
                    />
                    <Button
                      aria-label={`Remove ${name}`}
                      onClick={() => {
                        set(all.filter((_, j) => j !== i));
                        focus(`add-${list.at}`);
                      }}
                    >
                      Remove
                    </Button>
                  </div>
                );
              })}
              <Button
                id={`add-${list.at}`}
                onClick={() => {
                  set([...all, entry(list.kinds[0] === "mobile" ? "mobile" : "other")]);
                  focus(`${list.at}-${all.length}`);
                }}
              >
                Add {list.one}
              </Button>
            </fieldset>
          );
        })}

        <fieldset class="group">
          <legend>Addresses</legend>
          {form.addresses.map((a, i) => (
            <div key={i} class="address" role="group" aria-label={`Address ${i + 1}`}>
              <div class="line">
                <KindOf of={a} name={`address ${i + 1}`} kinds={["home", "work", "other"]} locked={locked} onChange={(kind) => setAddress(i, { kind })} />
                <Button
                  aria-label={`Remove address ${i + 1}`}
                  onClick={() => {
                    change({ addresses: form.addresses.filter((_, j) => j !== i) });
                    focus("add-address");
                  }}
                >
                  Remove
                </Button>
              </div>
              <label class="labelled">
                <span>Street</span>
                <textarea
                  id={`address-${i}`}
                  class="field"
                  rows={2}
                  dir="auto"
                  spellcheck={false}
                  maxLength={MAX_LINE}
                  readOnly={locked}
                  value={a.street}
                  onInput={(e) => setAddress(i, { street: e.currentTarget.value })}
                />
              </label>
              <div class="pair">
                <Text locked={locked} label="Town or city" value={a.city} onType={(city) => setAddress(i, { city })} />
                <Text locked={locked} label="Postcode" value={a.postcode} onType={(postcode) => setAddress(i, { postcode })} />
                <Text locked={locked} label="State or region" value={a.region} onType={(region) => setAddress(i, { region })} />
                <Text locked={locked} label="Country" value={a.country} onType={(country) => setAddress(i, { country })} />
              </div>
            </div>
          ))}
          <Button
            id="add-address"
            onClick={() => {
              change({ addresses: [...form.addresses, address()] });
              focus(`address-${form.addresses.length}`);
            }}
          >
            Add address
          </Button>
        </fieldset>

        <fieldset class="group">
          <legend>Birthday</legend>
          <div class="line">
            <select class="field" aria-label="Day" disabled={locked} value={day} onChange={(e) => birthday({ day: Number(e.currentTarget.value) })}>
              <option value={0}>Day</option>
              {Array.from({ length: 31 }, (_, i) => (
                <option key={i} value={i + 1}>
                  {i + 1}
                </option>
              ))}
            </select>
            <select class="field" aria-label="Month" disabled={locked} value={month} onChange={(e) => birthday({ month: Number(e.currentTarget.value) })}>
              <option value={0}>Month</option>
              {MONTHS.map((m, i) => (
                <option key={m} value={i + 1}>
                  {m}
                </option>
              ))}
            </select>
            <input
              class="field year"
              type="text"
              inputMode="numeric"
              aria-label="Year, if you know it"
              placeholder="Year"
              autocomplete="off"
              maxLength={4}
              readOnly={locked}
              value={year}
              onInput={(e) => birthday({ year: e.currentTarget.value })}
            />
          </div>
        </fieldset>

        <label class="labelled">
          <span>Note</span>
          <textarea
            class="field"
            rows={4}
            dir="auto"
            maxLength={longNote ? undefined : MAX_NOTE}
            readOnly={longNote || locked}
            aria-describedby={longNote ? "long-note" : undefined}
            value={form.note ?? ""}
            onInput={(e) => change({ note: e.currentTarget.value })}
          />
        </label>
        {longNote && (
          <p id="long-note" class="hint">
            This note is too long to change here. It stays as it is.
          </p>
        )}
      </div>
    </form>
  );
}
