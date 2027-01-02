// The Calculator (board: AppCalculator, without the ask box and without
// currency: ruling 6; a white window since step two, board PvCalculator).
// Standard, Scientific and Convert tabs, a history list, a 15-digit entry
// and the whole keyboard (digits, + - * / Enter Backspace Esc, %, brackets;
// Ctrl+C copies the answer).
//
// The page never works anything out. It assembles what was typed (entry.ts)
// and sends it: `calc_eval` and `calc_convert` answer with the text to show,
// the host keeps the history, and `calc_save_state` / `calc_load_state` keep
// the tab, angle, history and converter in ~/.local/state/pikko/apps/
// calculator.json, so a page that was released while hidden comes back as it
// was. Everything the host says is shown as text.
//
// The agent reads the Calculator by its keys (PAP) and works a sum out with
// calc.evaluate: the host's engine answers, as for =, and the answer comes
// back in the verb's result and shows on the display, unless the student is
// part way through a sum of their own.
import { useEffect, useRef, useState } from "preact/hooks";
import type { Angle } from "../../gen/apps/Angle";
import type { CalcEvalReply } from "../../gen/apps/CalcEvalReply";
import type { CalcGroupingReply } from "../../gen/apps/CalcGroupingReply";
import type { CalcLoadReply } from "../../gen/apps/CalcLoadReply";
import type { CalcState } from "../../gen/apps/CalcState";
import type { CalcTab } from "../../gen/apps/CalcTab";
import type { ConvCategory } from "../../gen/apps/ConvCategory";
import type { HistoryRow } from "../../gen/apps/HistoryRow";
import type { UnitGroup } from "../../gen/apps/UnitGroup";
import { appCall, onAppMenu } from "@plutos/app/appbridge";
import { Segmented } from "@plutos/app/components/Segmented";
import { registerVerb, type VerbResult } from "@plutos/app/pap/verbs";
import { type AppApi, startApp } from "@plutos/app";
import { failed, refused, startPap } from "@plutos/app/frame/pap";
import "./calc.css";
import { append, backspace, continuesAnswer, type Grouping, groupExpr, KEYBOARD_TOKENS, negate, plainAnswer } from "./entry";

const TABS = [
  { value: "standard", label: "Standard" },
  { value: "scientific", label: "Scientific" },
  { value: "convert", label: "Convert" },
] as const;

interface Key {
  label: string;
  /** What it adds to the entry (or the action's name). */
  token: string;
  name?: string;
  /** How it is drawn (PvCalculator): none for a digit or an editing key
   *  (ink), "fn" for C, ± and %, "op" for the operators (both blue), "eq" for =
   *  (the blue key), "sci" for the scientific keys. */
  kind?: "fn" | "op" | "eq" | "sci";
}

const k = (label: string, token = label, name?: string, kind?: Key["kind"]): Key => ({ label, token, name, kind });

/** A key's name for the agent: `calc.key.7`, `calc.key.plus`, `calc.key.square_root`. */
const papKey = (key: Key): string =>
  `calc.key.${/^\d$/.test(key.token) || key.token === "angle" ? key.token : (key.name ?? key.label).toLowerCase().replace(/\s+/g, "_")}`;

/** The longest sum the engine reads, in characters (pikko_apps_core::calc). */
export const MAX_EXPR = 200;

/** A sum as the keypad writes it: ×, ÷ and − for *, / and -. */
const asTyped = (expr: string): string => expr.replace(/\*/g, "×").replace(/\//g, "÷").replace(/-/g, "−");
// As drawn (PvCalculator): C ± % ÷, the digits with × − + down the side, and
// 0 . ⌫ = along the foot, = the one blue key. Brackets are on the keyboard
// and in the scientific keys.
const STANDARD: Key[][] = [
  [k("C", "clear", "Clear", "fn"), k("±", "negate", "plus minus", "fn"), k("%", "%", "percent", "fn"), k("÷", "÷", "divide", "op")],
  [k("7"), k("8"), k("9"), k("×", "×", "times", "op")],
  [k("4"), k("5"), k("6"), k("−", "−", "minus", "op")],
  [k("1"), k("2"), k("3"), k("+", "+", "plus", "op")],
  [k("0"), k(".", ".", "point"), k("⌫", "back", "Backspace"), k("=", "equals", "Equals", "eq")],
];
const SCIENTIFIC: Key[][] = [
  [k("sin", "sin(", "sin", "sci"), k("cos", "cos(", "cos", "sci"), k("tan", "tan(", "tan", "sci"), k("asin", "asin(", "asin", "sci"), k("acos", "acos(", "acos", "sci"), k("(", "(", "open bracket", "sci")],
  [k("atan", "atan(", "atan", "sci"), k("ln", "ln(", "ln", "sci"), k("log", "log(", "log", "sci"), k("exp", "exp(", "exp", "sci"), k("√", "sqrt(", "square root", "sci"), k(")", ")", "close bracket", "sci")],
  [k("π", "π", "pi", "sci"), k("e", "e", "e", "sci"), k("^", "^", "power", "sci"), k("!", "!", "factorial", "sci"), k("Deg", "angle", "", "sci")],
];

/** What a category starts with: the first of these that the host offers. */
const DEFAULT_PAIR: Record<ConvCategory, [string, string]> = {
  length: ["km", "mi"],
  mass: ["kg", "lb"],
  temperature: ["C", "F"],
  volume: ["l", "gal"],
  area: ["m2", "ft2"],
  speed: ["km/h", "mph"],
  data: ["GB", "MiB"],
};

interface Conv {
  category: ConvCategory;
  from: string;
  to: string;
  value: string;
}

function pairFor(units: UnitGroup[], category: ConvCategory): Conv {
  const group = units.find((g) => g.category === category) ?? units[0];
  const ids = group?.units.map((u) => u.id) ?? [];
  const [a, b] = DEFAULT_PAIR[category];
  return {
    category: group?.category ?? category,
    from: ids.includes(a) ? a : (ids[0] ?? a),
    to: ids.includes(b) ? b : (ids[1] ?? ids[0] ?? b),
    value: "",
  };
}

function report(what: string, e: unknown): void {
  console.log(`calculator: ${what} failed: ${e instanceof Error ? e.message : String(e)}`);
}

/** The answer (or the words for why not) of one host call. */
async function ask(call: Parameters<typeof appCall>[0]): Promise<CalcEvalReply> {
  return (await appCall(call)) as CalcEvalReply;
}

/** Puts `text` on the clipboard: through a field, in the key press that asked. */
function copyText(text: string): void {
  const field = document.createElement("textarea");
  field.value = text;
  field.setAttribute("readonly", "");
  field.className = "clip";
  document.body.append(field);
  field.select();
  try {
    document.execCommand("copy");
  } catch (e) {
    report("copy", e);
  }
  field.remove();
}

interface Entry {
  expr: string;
  /** What `=` showed, until the next key. */
  result: string | null;
  /** The sum that gave `result`, shown small above it. */
  worked: string;
  error: string | null;
}

const EMPTY: Entry = { expr: "", result: null, worked: "", error: null };

function Calculator({ boot }: { boot: Boot }) {
  const [tab, setTab] = useState<CalcTab>(boot.state?.mode ?? "standard");
  const [angle, setAngle] = useState<Angle>(boot.state?.angle ?? "degrees");
  const [history, setHistory] = useState<HistoryRow[]>(boot.state?.history ?? []);
  const [showHistory, setShowHistory] = useState(false);
  const [entry, setEntryState] = useState<Entry>(EMPTY);
  const [conv, setConvState] = useState<Conv>(() => {
    const c = boot.state?.convert;
    return c ?? pairFor(boot.units, "length");
  });
  // The newest converter, not the one the last render saw: the effect that
  // works it out when the tab opens can run after a key was typed into the
  // field, and must not undo it.
  const latestConv = useRef(conv);
  const setConv = (next: Conv | ((c: Conv) => Conv)) => {
    latestConv.current = typeof next === "function" ? next(latestConv.current) : next;
    setConvState(latestConv.current);
  };
  const [toText, setToText] = useState("");
  const [convError, setConvError] = useState<string | null>(null);

  // Keys that arrive while the host is still working out a sum wait their turn.
  const model = useRef(entry);
  const busy = useRef(false);
  const waiting = useRef<(() => void)[]>([]);
  const setEntry = (e: Entry) => {
    model.current = e;
    setEntryState(e);
  };
  const drain = () => {
    while (!busy.current) {
      const next = waiting.current.shift();
      if (!next) return;
      next();
    }
  };
  const turn = (run: () => void | Promise<void>) => {
    if (busy.current) {
      waiting.current.push(() => turn(run));
      return;
    }
    const r = run();
    if (r instanceof Promise) {
      busy.current = true;
      void r.finally(() => {
        busy.current = false;
        drain();
      });
    }
  };

  const grouping = boot.grouping;
  const shownFor = (e: Entry) => e.error ?? e.result ?? (groupExpr(e.expr, grouping) || "0");

  const press = (token: string) =>
    turn(() => {
      const e = model.current;
      if (token === "clear") {
        setEntry(EMPTY);
        return;
      }
      if (token === "angle") {
        setAngle((a) => (a === "degrees" ? "radians" : "degrees"));
        return;
      }
      if (token === "equals") return evaluate();
      if (token === "back") {
        setEntry({ ...EMPTY, expr: backspace(e.expr) });
        return;
      }
      if (token === "negate") {
        // On an answer, ± turns the answer itself round and carries on from it.
        const plain = e.result !== null ? plainAnswer(e.result) : e.expr;
        if (plain === null) return;
        setEntry({ ...EMPTY, expr: negate(asTyped(plain)) });
        return;
      }
      let base = e.expr;
      if (e.result !== null) {
        const plain = plainAnswer(e.result);
        base = continuesAnswer(token) && plain !== null ? plain : "";
      }
      setEntry({ ...EMPTY, expr: append(base, token) });
    });

  const evaluate = async () => {
    const e = model.current;
    if (e.result !== null || e.expr === "") return;
    try {
      const reply = await ask({
        call: "calc_eval",
        args: { expr: e.expr, mode: tab === "scientific" ? "scientific" : "standard", angle },
      });
      setHistory(reply.history);
      setEntry(
        reply.error === null
          ? { expr: e.expr, result: reply.text, worked: `${groupExpr(e.expr, grouping)} =`, error: null }
          : { expr: e.expr, result: null, worked: "", error: reply.error },
      );
    } catch (err) {
      report("calc_eval", err);
      setEntry({ ...e, error: "I couldn't work that out." });
    }
  };

  /** `calc.evaluate`: works `raw` out in its turn with the keys, as = does. */
  const evaluateVerb = (raw: string): Promise<VerbResult> => {
    const expr = asTyped(raw.trim());
    if (expr === "") return Promise.resolve(refused("There is no sum to work out."));
    if ([...expr].length > MAX_EXPR) return Promise.resolve(refused(`A sum is at most ${MAX_EXPR} characters.`));
    return new Promise((resolve) =>
      turn(async () => {
        try {
          const reply = await ask({ call: "calc_eval", args: { expr, mode: "scientific", angle } });
          setHistory(reply.history);
          if (reply.error !== null) {
            resolve(failed(reply.error));
            return;
          }
          // A sum the student is typing stays on the display.
          const e = model.current;
          if (e.expr === "" || e.result !== null || e.error !== null) {
            setEntry({ expr, result: reply.text, worked: `${groupExpr(expr, grouping)} =`, error: null });
          }
          resolve({ status: "done", message: reply.text });
        } catch (err) {
          report("calc_eval", err);
          resolve(failed("I couldn't work that out."));
        }
      }),
    );
  };
  const verbs = useRef({ evaluateVerb });
  verbs.current = { evaluateVerb };
  useEffect(() => {
    startPap();
    return registerVerb(
      { id: "calc.evaluate", label: "Work out a sum", params: [{ name: "expression", kind: "string" }], risk: "read", undo: "none" },
      (p) => verbs.current.evaluateVerb(p.expression as string),
    );
    // Once: the verb reads the latest state through a ref.
  }, []);

  const copy = () => {
    // On Convert the result is the converted value the person sees.
    const e = model.current;
    const text = tab === "convert" ? toText : (e.result ?? (e.error === null ? groupExpr(e.expr, grouping) : ""));
    if (text !== "") copyText(text);
  };

  // The keyboard: one handler for the page.
  const onKey = (ev: KeyboardEvent) => {
    const target = ev.target as HTMLElement | null;
    const typing = target instanceof HTMLInputElement || target instanceof HTMLSelectElement;
    if (ev.key === "Escape") {
      if (showHistory) setShowHistory(false);
      else if (tab !== "convert") press("clear");
      else clearConvert();
      ev.preventDefault();
      return;
    }
    if (tab === "convert" || typing) return;
    if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === "c") {
      ev.preventDefault();
      copy();
      return;
    }
    if (ev.ctrlKey || ev.metaKey || ev.altKey) return;
    // A key that has focus keeps its own Enter and Space (Tab reaches them).
    const onKeypad = target?.closest(".keys, .hist-list, .display") != null && target instanceof HTMLButtonElement;
    if (ev.key === "Enter" || ev.key === "=") {
      if (ev.key === "Enter" && onKeypad) return;
      ev.preventDefault();
      press("equals");
      return;
    }
    if (showHistory) return;
    if (ev.key === "Backspace") {
      ev.preventDefault();
      press("back");
    } else if (ev.key === "Delete") {
      ev.preventDefault();
      press("clear");
    } else if (/^[0-9]$/.test(ev.key)) {
      ev.preventDefault();
      press(ev.key);
    } else if (KEYBOARD_TOKENS[ev.key] !== undefined) {
      ev.preventDefault();
      press(KEYBOARD_TOKENS[ev.key] as string);
    }
  };
  // The menu bar's View and Edit items: the same actions as the tabs, the
  // copy key and the History panel's Clear history.
  const onMenu = (item: string) => {
    switch (item) {
      case "view.standard":
      case "view.scientific":
      case "view.convert":
        setTab(item.slice("view.".length) as CalcTab);
        setShowHistory(false);
        break;
      case "edit.copy_result":
        copy();
        break;
      case "edit.clear_history":
        setHistory([]);
        break;
    }
  };
  const menuRef = useRef(onMenu);
  menuRef.current = onMenu;
  useEffect(() => onAppMenu((item) => menuRef.current(item)), []);
  const keyRef = useRef(onKey);
  keyRef.current = onKey;
  useEffect(() => {
    const h = (ev: KeyboardEvent) => keyRef.current(ev);
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  }, []);

  // ---- converter
  const seq = useRef(0);
  const convertWith = async (c: Conv, from: string, to: string, text: string): Promise<string> => {
    const mine = ++seq.current;
    try {
      const r = await ask({ call: "calc_convert", args: { category: c.category, from, to, value: text } });
      if (mine !== seq.current) return "\0stale";
      setConvError(r.error);
      return r.text;
    } catch (e) {
      report("calc_convert", e);
      return "";
    }
  };
  const forward = async (c: Conv) => {
    const out = await convertWith(c, c.from, c.to, c.value);
    if (out !== "\0stale") setToText(out);
  };
  const onFrom = (value: string) => {
    const c = { ...conv, value };
    setConv(c);
    void forward(c);
  };
  const onTo = async (text: string) => {
    setToText(text);
    const out = await convertWith(conv, conv.to, conv.from, text);
    if (out !== "\0stale") setConv((c) => ({ ...c, value: out }));
  };
  const setUnits = (patch: Partial<Conv>) => {
    const c = { ...conv, ...patch };
    setConv(c);
    void forward(c);
  };
  const setCategory = (category: ConvCategory) => {
    const c = { ...pairFor(boot.units, category), value: conv.value };
    setConv(c);
    void forward(c);
  };
  const swap = () => {
    const c = { ...conv, from: conv.to, to: conv.from, value: toText };
    setConv(c);
    void forward(c);
  };
  const clearConvert = () => {
    const c = { ...conv, value: "" };
    setConv(c);
    setToText("");
    setConvError(null);
  };
  useEffect(() => {
    if (tab === "convert") void forward(latestConv.current);
    // The converter is worked out when it is shown; typing and the unit
    // choices work it out themselves.
  }, [tab]);

  // ---- keeping state
  const first = useRef(true);
  useEffect(() => {
    if (first.current) {
      first.current = false;
      return;
    }
    const state: CalcState = { mode: tab, angle, history, convert: conv };
    appCall({ call: "calc_save_state", args: { state } }).catch((e: unknown) => report("calc_save_state", e));
  }, [tab, angle, history, conv]);

  const big = shownFor(entry);
  const scroller = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (scroller.current) scroller.current.scrollLeft = scroller.current.scrollWidth;
  }, [big]);
  const size = big.length > 16 ? "xs" : big.length > 11 ? "s" : "m";
  const units = boot.units.find((g) => g.category === conv.category)?.units ?? [];

  const pad = (rows: Key[][]) =>
    rows.map((row) =>
      row.map((key) => {
        const label = key.token === "angle" ? (angle === "degrees" ? "Deg" : "Rad") : key.label;
        return (
          <button
            key={key.token}
            type="button"
            class={`key ${key.kind ?? "num"}`}
            data-pap-key={papKey(key)}
                        aria-label={key.token === "angle" ? `Angle: ${angle}` : (key.name ?? key.label)}
            onMouseDown={(ev) => ev.preventDefault()}
            onClick={() => press(key.token)}
          >
            {label}
          </button>
        );
      }),
    );

  return (
    <main class="calc">
      <Segmented<CalcTab>
        label="Calculator mode"
        papKey="calc.mode"
        options={[...TABS]}
        value={tab}
        onChange={(t) => {
          setTab(t);
          setShowHistory(false);
        }}
      />
      {tab === "convert" ? (
        <section class="convert" aria-label="Convert">
          <label class="field">
            <span class="cap">Kind</span>
            <select value={conv.category} aria-label="Kind" data-pap-key="calc.convert.kind" onChange={(e) => setCategory(e.currentTarget.value as ConvCategory)}>
              {boot.units.map((g) => (
                <option key={g.category} value={g.category}>
                  {g.category.charAt(0).toUpperCase() + g.category.slice(1)}
                </option>
              ))}
            </select>
          </label>
          <div class="conv-row">
            <input
              class="num-in"
              type="text"
              inputMode="decimal"
              aria-label="From value"
              data-pap-key="calc.convert.from"
              value={conv.value}
              autocomplete="off"
              onInput={(e) => onFrom(e.currentTarget.value)}
            />
            <select value={conv.from} aria-label="From unit" data-pap-key="calc.convert.from_unit" onChange={(e) => setUnits({ from: e.currentTarget.value })}>
              {units.map((u) => (
                <option key={u.id} value={u.id}>
                  {u.label}
                </option>
              ))}
            </select>
          </div>
          <button type="button" class="swap" aria-label="Swap units" data-pap-key="calc.convert.swap" onClick={swap}>
            ⇅
          </button>
          <div class="conv-row">
            <input
              class="num-in out"
              type="text"
              inputMode="decimal"
              aria-label="To value"
              data-pap-key="calc.convert.to"
              value={toText}
              autocomplete="off"
              onInput={(e) => void onTo(e.currentTarget.value)}
            />
            <select value={conv.to} aria-label="To unit" data-pap-key="calc.convert.to_unit" onChange={(e) => setUnits({ to: e.currentTarget.value })}>
              {units.map((u) => (
                <option key={u.id} value={u.id}>
                  {u.label}
                </option>
              ))}
            </select>
          </div>
          {convError !== null ? (
            <p class="conv-error" role="alert">
              {convError}
            </p>
          ) : null}
        </section>
      ) : (
        <>
          <section class="display" aria-label="Display">
            <button
              type="button"
              class="hist-btn"
              data-pap-key="calc.history"
              aria-expanded={showHistory ? "true" : "false"}
              onMouseDown={(ev) => ev.preventDefault()}
              onClick={() => setShowHistory((s) => !s)}
            >
              History
            </button>
            <div class="worked" aria-hidden="true">
              {entry.worked}
            </div>
            {/* A live group named "Result" plus its own text (aria-labelledby on a
                hidden word and the answer): an aria-label alone would hide the
                answer from the AT-SPI tree, which the rig reads. */}
            <span id="answer-label" class="sr">
              Result
            </span>
            <div
              class={`answer ${size}`}
              ref={scroller}
              role="group"
              data-pap-key="calc.result"
              aria-labelledby="answer-label answer-text"
              aria-live="polite"
            >
              <span id="answer-text" class="answer-text">
                {big}
              </span>
            </div>
          </section>
          {showHistory ? (
            <section class="history" aria-label="History panel">
              <div class="hist-head">
                <span class="cap">History</span>
                <button type="button" class="link" data-pap-key="calc.history.clear" onClick={() => setHistory([])}>
                  Clear history
                </button>
              </div>
              {history.length === 0 ? (
                <p class="empty">Nothing yet. Press = and it appears here.</p>
              ) : (
                <ul class="hist-list" aria-label="History">
                  {history.map((row, i) => (
                    <li key={`${i}-${row.expr}`}>
                      <button
                        type="button"
                        class="hrow"
                        onClick={() => {
                          const plain = plainAnswer(row.result);
                          setEntry({ ...EMPTY, expr: plain ?? row.expr });
                          setShowHistory(false);
                        }}
                      >
                        <span class="h-expr">{groupExpr(row.expr, grouping)}</span>
                        <span class="h-res">{row.result}</span>
                      </button>
                    </li>
                  ))}
                </ul>
              )}
            </section>
          ) : (
            <>
              {tab === "scientific" ? <div class="keys sci-keys">{pad(SCIENTIFIC)}</div> : null}
              <div class="keys main-keys">{pad(STANDARD)}</div>
            </>
          )}
        </>
      )}
    </main>
  );
}

interface Boot {
  state: CalcState | null;
  units: UnitGroup[];
  grouping: Grouping;
}

/** Waits for what the host kept, then draws the Calculator in it. */
function Start({ app: _app }: { app: AppApi }) {
  const [boot, setBoot] = useState<Boot | null>(null);
  useEffect(() => {
    Promise.all([appCall({ call: "calc_load_state" }), appCall({ call: "calc_grouping" })]).then(
      ([loaded, g]) => {
        const l = loaded as CalcLoadReply;
        setBoot({ state: l.state, units: l.units, grouping: (g as CalcGroupingReply).grouping });
      },
      (e: unknown) => report("calc_load_state", e),
    );
  }, []);
  return boot ? <Calculator boot={boot} /> : null;
}

startApp((app) => <Start app={app} />, { look: "light" });
