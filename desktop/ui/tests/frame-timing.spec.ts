// Numbers behind the motion tokens in src/lib/tokens.css. These do
// not assert a speed (a runner is not the founder's laptop and has no GPU);
// they print what they measured, prefixed FRAMETIMING, so a run's log is the
// evidence, and they fail only if a measurement could not be made. What they
// can say is about CPU work on the page's main thread (layout, script), which
// is the same on any machine; paint and composite on a real GPU are not
// measured here.
import { expect, test, type Page } from "@playwright/test";
import { emit, mount } from "./harness";

const say = (what: string, data: unknown) => console.log(`FRAMETIMING ${what} ${JSON.stringify(data)}`);

/** The gaps between animation frames over `ms`, in milliseconds. */
function frameGaps(page: Page, ms: number) {
  return page.evaluate(
    (span) =>
      new Promise<number[]>((done) => {
        const gaps: number[] = [];
        let last = performance.now();
        const t0 = last;
        const tick = (now: number) => {
          gaps.push(now - last);
          last = now;
          if (now - t0 < span) requestAnimationFrame(tick);
          else done(gaps);
        };
        requestAnimationFrame(tick);
      }),
    ms,
  );
}

const stats = (gaps: number[]) => {
  const s = [...gaps].sort((a, b) => a - b);
  const q = (p: number) => Math.round(s[Math.min(s.length - 1, Math.floor(p * s.length))]! * 10) / 10;
  return { frames: gaps.length, median: q(0.5), p95: q(0.95), max: q(1), over33: gaps.filter((g) => g > 33.4).length };
};

for (const surface of ["cmdbar", "control", "history", "wallpaper", "overview", "appsgrid"]) {
  test(`open ${surface}: time to ready and frame gaps while it enters`, async ({ page }) => {
    const base = await page.evaluate(() => performance.now());
    void base;
    const t0 = Date.now();
    await mount(page, surface, surface === "history" ? [{ event: "history", data: [] }] : [], { motion: true });
    const ready = Date.now() - t0;
    await page.evaluate(() => window.__pikkoMotion!("enter"));
    const gaps = await frameGaps(page, 600);
    say(`open ${surface}`, { readyMs: ready, ...stats(gaps) });
    expect(gaps.length).toBeGreaterThan(3);
  });
}

test("a slider drag: width and left against translate, same page (translate was tried and not adopted: see the doc)", async ({ page }) => {
  await mount(page, "control", [], { motion: true });
  const result = await page.evaluate(() => {
    const make = (kind: "old" | "new") => {
      const track = document.createElement("div");
      Object.assign(track.style, { position: "fixed", left: "100px", top: kind === "old" ? "100px" : "200px", width: "300px", height: "6px" });
      const fill = document.createElement("div");
      const thumb = document.createElement("div");
      Object.assign(fill.style, { position: "absolute", inset: "0", background: "#eaf0f5" });
      Object.assign(thumb.style, { position: "absolute", top: "50%", left: "0", width: "18px", height: "18px", margin: "-9px 0 0 -9px", background: "#eaf0f5" });
      track.append(fill, thumb);
      document.body.append(track);
      return { track, fill, thumb };
    };
    const run = (kind: "old" | "new") => {
      const { track, fill, thumb } = make(kind);
      const t0 = performance.now();
      for (let i = 0; i < 3000; i++) {
        const v = (i * 7) % 101;
        if (kind === "old") {
          fill.style.width = `${v}%`;
          thumb.style.left = `${v}%`;
        } else {
          fill.style.translate = `${(v - 100) * 3}px 0`;
          thumb.style.translate = `${v * 3}px 0`;
        }
        // What the page does on a pointer move: reads where the track is.
        track.getBoundingClientRect();
      }
      return performance.now() - t0;
    };
    run("old");
    run("new"); // warm up both
    return { oldMs: run("old"), newMs: run("new") };
  });
  say("slider 3000 moves, each followed by a layout read", result);
  expect(result.oldMs).toBeGreaterThan(0);
});

test("a banner list that changes: reports to the host", async ({ page }) => {
  await mount(page, "banners", [], { motion: true });
  const note = (id: number) => ({ id, app: "Mail", summary: `Mail ${id}`, body: "Hello", actions: [], clickable: false });
  const t0 = Date.now();
  for (let i = 1; i <= 6; i++) {
    await emit(page, { event: "banners", data: [note(i), note(i + 1), note(i + 2)] });
  }
  const gaps = await frameGaps(page, 500);
  const sent = await page.evaluate(() => window.__mockBridge!.calls.map((c) => c.call));
  say("six banner changes", {
    ms: Date.now() - t0,
    setInputRects: sent.filter((c) => c === "surface_set_input_rects").length,
    requestHeight: sent.filter((c) => c === "surface_request_height").length,
    ...stats(gaps),
  });
});
