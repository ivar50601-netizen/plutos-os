#!/usr/bin/env node
// Fails when a file still uses a colour from the old brown look.
//   node tools/old-colours.mjs          exit 1 and name each line
//   node tools/old-colours.mjs --list   counts per file, exit 0 (1 if an exception is stale)
// tools/old-colours.allow lists the exceptions, each with its reason. An
// exception that matches no tracked file fails too: a moved or deleted file's
// line would otherwise quietly allow a new file at that path later.
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

// The brand's own values first, then the tans and creams drawn beside them.
const OLD = `8E3B22 C98E62 6B2A17 F4E6D2 8CCBEA 2E2B33 16141A FBF5EC E9DECF 245A73 A8532E D3A27B 3A3640 6E6775 A8A2AF
  D9CDC0 DBB89D D2A786 D2A785 D4AB8C C5B8A8 F1E4D3 FBF6EE D4C8BC CABEAF F1DCC3 EFDCC4 F6E8D6 F8F1E6 DDAE89 FAF1E3`.split(/\s+/);
const HEX = new RegExp(`(?:#|\\b0x)(${OLD.join("|")})(?:[0-9a-f]{2})?(?![0-9a-z])`, "gi");
const RGB = /\brgba?\(\s*(\d{1,3})\s*[,\s]\s*(\d{1,3})\s*[,\s]\s*(\d{1,3})(?![\d.])/gi;
const known = new Set(OLD);
const hex = (r, g, b) => [r, g, b].map((n) => Number(n).toString(16).padStart(2, "0")).join("").toUpperCase();

/** Every old colour in the text, in order, with its line. */
export function findOld(text) {
  return text.split("\n").flatMap((line, i) => {
    const found = [...line.matchAll(HEX)].map((m) => ({ at: m.index, colour: `#${m[1].toUpperCase()}` }));
    for (const m of line.matchAll(RGB)) {
      const h = hex(m[1], m[2], m[3]);
      if (known.has(h)) found.push({ at: m.index, colour: `#${h}` });
    }
    return found.sort((a, b) => a.at - b.at).map(({ colour }) => ({ line: i + 1, colour }));
  });
}

/** The paths of an allow file (`path: reason`; a path ending in / is a folder). */
export function parseAllow(text) {
  return text
    .split("\n")
    .map((l) => l.trim())
    .filter((l) => l && !l.startsWith("#"))
    .map((l) => {
      const m = /^([^:]+):\s*(\S.*)$/.exec(l);
      if (!m) throw new Error(`${l}: an exception needs a reason ("path: why")`);
      return m[1].trim();
    });
}

/** Whether a path is one of the exceptions (a path ending in / is a folder). */
export function allowed(file, allow) {
  return allow.some((a) => (a.endsWith("/") ? file.startsWith(a) : file === a));
}

/** The exceptions that match none of the files. */
export function staleAllow(allow, files) {
  return allow.filter((a) => !files.some((f) => allowed(f, [a])));
}

function main() {
  const root = join(dirname(fileURLToPath(import.meta.url)), "..");
  const allow = parseAllow(readFileSync(join(root, "tools/old-colours.allow"), "utf8"));
  // In a test container the checkout belongs to another user, and git refuses it unless told to trust it.
  const tracked = execFileSync("git", ["-c", `safe.directory=${root}`, "ls-files", "-z"], { cwd: root, encoding: "utf8", maxBuffer: 1 << 26 }).split("\0").filter(Boolean);
  const stale = staleAllow(allow, tracked);
  for (const a of stale) console.log(`tools/old-colours.allow: ${a} matches no file in the repository; remove its line (or fix the path)`);
  const files = tracked.filter((f) => !allowed(f, allow));
  const list = process.argv.includes("--list");
  let total = 0;
  for (const f of files) {
    let text;
    try {
      text = readFileSync(join(root, f));
    } catch {
      continue; // a link to nowhere, or a file removed but not yet committed
    }
    if (text.subarray(0, 8000).includes(0)) continue; // a picture or a font
    const found = findOld(text.toString("utf8"));
    if (found.length === 0) continue;
    total += found.length;
    if (list) console.log(`${String(found.length).padStart(5)}  ${f}`);
    else for (const { line, colour } of found) console.log(`${f}:${line}: ${colour}`);
  }
  console.log(total === 0 ? "No old colours." : `${total} old colours. Use a role from desktop/ui/packages/app/src/tokens.css, or its value.`);
  if ((total > 0 && !list) || stale.length > 0) process.exit(1);
}
if (process.argv[1] === fileURLToPath(import.meta.url)) main();
