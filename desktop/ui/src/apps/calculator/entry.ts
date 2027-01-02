// The Calculator's entry line: pure text handling, nothing is worked out here.
// The page assembles what the person typed (operators as ×, ÷ and −, a number
// stops at 15 digits, one point to a number) and shows it grouped the way the
// host said; the host's engine (pikko_apps_core::calc) does every sum.

export type Grouping = "western" | "indian";

/** A number takes at most this many digits (the board's cap). */
export const MAX_DIGITS = 15;

const OPS = "+−×÷^";
const isDigit = (c: string | undefined): boolean => c !== undefined && c >= "0" && c <= "9";
const isOp = (c: string | undefined): boolean => c !== undefined && OPS.includes(c);

/** The keypad's and the keyboard's operator characters, as the engine reads them. */
export const KEYBOARD_TOKENS: Record<string, string> = {
  "+": "+",
  "-": "−",
  "*": "×",
  "/": "÷",
  "^": "^",
  "(": "(",
  ")": ")",
  "%": "%",
  "!": "!",
  ".": ".",
  ",": ".",
};

/** `1234567` as "1,234,567" or "12,34,567". Same rule as the engine's `group`. */
export function groupInt(int: string, g: Grouping): string {
  let out = "";
  for (let i = 0; i < int.length; i++) {
    const rem = int.length - i;
    const sep = g === "western" ? rem % 3 === 0 : rem === 3 || (rem > 3 && (rem - 3) % 2 === 0);
    if (i > 0 && sep) out += ",";
    out += int[i];
  }
  return out;
}

/** The whole-number part of every number in `expr`, grouped; nothing else changes. */
export function groupExpr(expr: string, g: Grouping): string {
  return expr.replace(/(\d+)(\.\d*)?/g, (_m, int: string, frac: string | undefined) => groupInt(int, g) + (frac ?? ""));
}

/** The number being typed at the end of `expr` ("" when it ends in anything else). */
export function trailingNumber(expr: string): string {
  return /[0-9.]*$/.exec(expr)?.[0] ?? "";
}

function openBrackets(expr: string): number {
  let n = 0;
  for (const c of expr) {
    if (c === "(") n++;
    else if (c === ")") n--;
  }
  return n;
}

export function isOperator(token: string): boolean {
  return token.length === 1 && isOp(token);
}

/** Does `token` carry on from an answer (instead of starting a new sum)? */
export function continuesAnswer(token: string): boolean {
  return isOperator(token) || token === "%" || token === "!";
}

/** `expr` with `token` added, or `expr` itself when the token can't go there. */
export function append(expr: string, token: string): string {
  const last = expr.at(-1);
  if (isDigit(token)) {
    const n = trailingNumber(expr);
    return n.replace(/\D/g, "").length >= MAX_DIGITS ? expr : expr + token;
  }
  if (token === ".") {
    const n = trailingNumber(expr);
    if (n.includes(".")) return expr;
    return n === "" ? `${expr}0.` : `${expr}.`;
  }
  if (isOperator(token)) {
    if (expr === "") return token === "−" ? token : expr;
    if (last === "(") return token === "−" ? expr + token : expr;
    if (isOp(last)) {
      if (expr.length === 1) return expr;
      return expr.slice(0, -1) + token;
    }
    return expr + token;
  }
  if (token === "%" || token === "!") {
    return isDigit(last) || last === ")" || last === "%" || last === "π" || last === "e" ? expr + token : expr;
  }
  if (token === ")") {
    return openBrackets(expr) > 0 && last !== "(" && !isOp(last) ? expr + token : expr;
  }
  // "(", π, e and the functions ("sin(", "sqrt(" …).
  return expr + token;
}

const FUNCTION_END = /(?:asin|acos|atan|sin|cos|tan|ln|log|exp|sqrt)\($/;

/** `expr` without its last key: a whole function name counts as one. */
export function backspace(expr: string): string {
  const fn = FUNCTION_END.exec(expr);
  if (fn) return expr.slice(0, fn.index);
  return Array.from(expr).slice(0, -1).join("");
}

/** The longest a carried answer is written out in digits; a longer one (1e+120) is carried as a bracket. */
const WRITTEN_OUT = 60;

/** An answer as text to carry on from: its commas dropped, and an answer shown
 * with an exponent ("1e+12", "1.5e-7") written out in digits, or as
 * "(1×10^120)" when that would be very long. `null` when it is not a number. */
export function plainAnswer(text: string): string | null {
  if (/^-?[\d,]+(\.\d+)?$/.test(text)) return text.replaceAll(",", "");
  const m = /^(-?)(\d)(?:\.(\d+))?e([+-])(\d+)$/.exec(text);
  if (!m) return null;
  const [, minus, first, rest = "", sign, power] = m as unknown as [string, string, string, string | undefined, string, string];
  const digits = first + rest;
  const n = Number(power);
  let written: string;
  if (sign === "+") {
    const at = 1 + n;
    written = digits.length <= at ? digits + "0".repeat(at - digits.length) : `${digits.slice(0, at)}.${digits.slice(at)}`;
  } else {
    written = `0.${"0".repeat(n - 1)}${digits}`;
  }
  if (written.length <= WRITTEN_OUT) return minus + written;
  return `${minus === "" ? "" : "−"}(${rest === "" ? first : `${first}.${rest}`}×10^${sign === "-" ? "−" : ""}${n})`;
}

/** `expr` with the sign of its last number turned round (±): a minus that
 * belongs to that number (at the start, or after "(" or an operator) is
 * taken off, otherwise one is put in front of it. Nothing changes when the
 * sum does not end in a number. The engine reads a minus after an operator
 * as the number's own sign ("2×−3"). */
export function negate(expr: string): string {
  const n = trailingNumber(expr);
  // A very large or small answer carried as one bracket: "(1×10^120)".
  if (n === "" && /^−?\([^()]*\)$/.test(expr)) return expr.startsWith("−") ? expr.slice(1) : `−${expr}`;
  if (n === "") return expr;
  const at = expr.length - n.length;
  const before = expr[at - 1];
  if (before === "−") {
    const prior = expr[at - 2];
    if (prior === undefined || prior === "(" || isOp(prior)) return expr.slice(0, at - 1) + n;
  }
  return `${expr.slice(0, at)}−${n}`;
}
