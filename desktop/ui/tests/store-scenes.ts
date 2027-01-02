// The demo pictures of the App store's tests: simple scenes, 400 x 240, whose
// middle is the app's icon. They are made up for these tests and ship nowhere.
const ground = (fill: string) => `<rect width="400" height="240" fill="${fill}"/>`;
const dot = (x: number, y: number, r: number, fill: string, opacity = 1) => `<circle cx="${x}" cy="${y}" r="${r}" fill="${fill}" opacity="${opacity}"/>`;
const shape = (d: string, fill: string) => `<path d="${d}" fill="${fill}"/>`;
const line = (d: string, stroke: string, width: number) => `<path d="${d}" fill="none" stroke="${stroke}" stroke-width="${width}" stroke-linecap="round"/>`;
const times = (n: number, f: (i: number) => string) => Array.from({ length: n }, (_, i) => f(i)).join("");

/** A night sky, a ringed planet and a tent on a hill. */
const stars =
  ground("#141B4D") +
  times(42, (i) => dot((i * 97 + 31) % 400, (i * 53 + 17) % 150, i % 3 ? 1.3 : 2.2, "#fff", 0.9)) +
  dot(300, 74, 46, "#F2B45A") +
  shape("M232 92c40 22 110 8 140-34-14 48-104 78-140 34z", "#FBE3B0") +
  dot(96, 60, 15, "#8FB0FF") +
  shape("M0 190q100-60 210-22t190-20v92H0z", "#2A3A8C") +
  shape("M0 214q140-40 400-8v34H0z", "#0C1136") +
  shape("M120 214l14-52 14 52z", "#fff") +
  shape("M128 184h12v8h-12z", "#C42F38");

/** A boat, the sea and two fish. */
const harbour =
  ground("#7ED0E8") +
  dot(326, 54, 26, "#FFF3C4") +
  shape("M0 104q50-14 100 0t100 0 100 0 100 0v136H0z", "#2F9CC1") +
  shape("M0 146q50-14 100 0t100 0 100 0 100 0v94H0z", "#17708F") +
  shape("M112 98h116l-20 32h-78z", "#C6540A") +
  shape("M168 24v70h-52z", "#fff") +
  shape("M176 36v58h38z", "#FFE0CF") +
  shape("M262 190q28-24 56 0-28 24-56 0zM318 190l18-13v26z", "#F2B45A") +
  shape("M58 206q18-15 36 0-18 15-36 0zM58 206l-12-9v18z", "#8FE0D0");

/** A steaming pot on a table. */
const kitchen =
  ground("#FFEFC6") +
  shape("M0 178h400v62H0z", "#E8920F") +
  shape("M116 96h168v62q0 34-34 34h-100q-34 0-34-34z", "#C42F38") +
  shape("M104 86h192v16H104z", "#8E1F27") +
  shape("M70 108h46v14H70zM284 108h46v14h-46z", "#8E1F27") +
  [160, 200, 240].map((x) => line(`M${x} 70q-12-14 0-26t0-26`, "#fff", 7)).join("");

/** A car on a road at sunset. */
const drift =
  ground("#FF9A5A") +
  dot(290, 96, 52, "#FFE0A3") +
  shape("M0 140l70-56 60 44 70-66 90 74 60-34 50 40v60H0z", "#C2456B") +
  shape("M0 160h400v80H0z", "#3B2154") +
  shape("M170 160h60l120 80H50z", "#4F3270") +
  shape("M196 168h8l4 18h-16zM190 198h20l5 30h-30z", "#FFE0A3") +
  shape("M238 206q4-26 24-28h42q20 2 26 28l8 4v20H230v-20z", "#E5484D") +
  shape("M254 202q4-16 14-17h30q10 1 14 17z", "#BFE3FF") +
  dot(252, 230, 11, "#160C22") +
  dot(318, 230, 11, "#160C22");

/** A king on a chess board. */
const chess =
  ground("#1D3B36") +
  times(32, (i) => {
    const row = i >> 3;
    return shape(`M${(i % 8) * 50} ${140 + row * 25}h50v25h-50z`, (i + row) % 2 ? "#2F5E55" : "#CFE8DF");
  }) +
  shape("M150 196h100v-14q-24-12-24-46 26-10 26-40a52 40 0 0 0-104 0q0 30 26 40 0 34-24 46z", "#F2B45A") +
  shape("M194 26h12v14h12v11h-12v14h-12V51h-12V40h12z", "#F2B45A");

/** Towers, lit windows and trees. */
const town =
  ground("#CFE0FF") +
  dot(76, 56, 24, "#fff") +
  shape("M0 120h44V76h52v44h34V52h58v68h26V88h54v32h34V62h50v58h48v120H0z", "#8FB0FF") +
  shape("M0 168h60v-36h66v36h30v-62h72v62h36v-28h60v28h76v72H0z", "#1F4FC4") +
  times(8, (i) => shape(`M${168 + (i % 4) * 14} ${i > 3 ? 136 : 118}h7v9h-7z`, "#FFE9A8")) +
  shape("M0 206h400v34H0z", "#178A6C") +
  [40, 110, 270, 350].map((x) => dot(x, 200, 17, "#2FB48D")).join("");

/** Blots of paint and a brush. */
const paint =
  ground("#FFE3DC") +
  dot(120, 110, 72, "#6A4FC8") +
  dot(210, 84, 54, "#FF8E88", 0.92) +
  dot(248, 152, 62, "#F2B45A", 0.9) +
  dot(150, 176, 46, "#178A6C", 0.9) +
  shape("M300 28l24 12-62 128-22 24 0-34z", "#12151C") +
  shape("M262 168l-22 24 0-34z", "#1F4FC4");

/** Hills in a viewfinder. */
const photo =
  ground("#BFE6DA") +
  dot(300, 64, 28, "#fff") +
  shape("M0 180l100-96 70 62 74-84 156 126v52H0z", "#5DB39A") +
  shape("M0 210q120-54 400-14v44H0z", "#178A6C") +
  line("M60 40h-24v24M340 40h24v24M60 204h-24v-24M340 204h24v-24", "#fff", 6);

/** A keyboard. */
const typing =
  ground("#2F7FC1") +
  times(30, (i) => `<rect x="${28 + (i % 10) * 35}" y="${84 + Math.floor(i / 10) * 40}" width="29" height="32" rx="7" fill="${[3, 14, 15, 26].includes(i) ? "#FFE0A3" : "#fff"}"/>`) +
  shape("M80 206h240v18H80z", "#fff");

/** Nothing but white: the hardest picture to read words on. */
const white = ground("#fff");

const SCENES: Record<string, string> = { stars, harbour, kitchen, drift, chess, town, paint, photo, typing, white };

/** The picture `name` as an SVG file. */
export function scene(name: string): string {
  const drawn = SCENES[name];
  if (drawn === undefined) throw new Error(`no demo picture ${name}`);
  return `<svg xmlns="http://www.w3.org/2000/svg" width="1600" height="960" viewBox="0 0 400 240">${drawn}</svg>`;
}
