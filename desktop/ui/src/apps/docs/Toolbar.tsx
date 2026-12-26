// Docs' own tools in the shared bar (office/EditorBar.tsx): undo, the
// paragraph's style, bold, italic and underline, its alignment, a list, a
// table and a picture. What has no place in the row is under More: a link, the
// font, its size and colour, a numbered list and a page break. A link's
// address and a picture's words and width are asked for in a row under the bar.
import type { Command } from "prosemirror-state";
import type { EditorView } from "prosemirror-view";
import { useState } from "preact/hooks";
import { redo, redoDepth, undo, undoDepth } from "prosemirror-history";
import { toggleMark } from "prosemirror-commands";
import { addColumnAfter, addRowAfter, deleteColumn, deleteRow, deleteTable, isInTable } from "prosemirror-tables";
import {
  blockKind,
  currentAlign,
  inList,
  insertPageBreak,
  insertTable,
  linkFrom,
  markActive,
  markAttr,
  selectedImage,
  setAlign,
  setHeaderRows,
  setHeading,
  setImage,
  setLink,
  setMark,
  setParagraph,
  tableHeaderRows,
  toggleList,
} from "./commands";
import { ALIGNS, type Align, FONT_LABEL, FONTS, type Font, schema } from "./schema";
import { BarIcon, type BarItem, BarKey, BarLine, BarMenu, BarPick, focusOnce, type IconName } from "../office/EditorBar";
import { word } from "../office/words";

const COLOURS: { label: string; rgb: { r: number; g: number; b: number } | null }[] = [
  { label: "Automatic", rgb: null },
  { label: "Black", rgb: { r: 0, g: 0, b: 0 } },
  { label: "Grey", rgb: { r: 89, g: 89, b: 89 } },
  { label: "Red", rgb: { r: 192, g: 0, b: 0 } },
  { label: "Blue", rgb: { r: 0, g: 70, b: 170 } },
  { label: "Green", rgb: { r: 0, g: 112, b: 60 } },
];
const SIZES = [8, 9, 10, 11, 12, 14, 16, 18, 20, 24, 28, 36];
const WIDTHS = [25, 50, 75, 100];

const m = schema.marks;
const n = schema.nodes;

const ALIGN_ICON: Record<Align, IconName> = { Left: "left", Center: "center", Right: "right", Justify: "justify" };

/** Runs an editor command and gives the keyboard back to the text. */
const runner = (view: EditorView) => (cmd: Command) => {
  cmd(view.state, view.dispatch, view);
  view.focus();
};

/** The tools in the row. */
export function DocTools({ view, onAddImage }: { view: EditorView; onAddImage(): void }) {
  const run = runner(view);
  const state = view.state;
  const mark = (name: "strong" | "em" | "underline") => markActive(state, m[name]!);
  const kind = blockKind(state);
  const align: Align = currentAlign(state);
  const headers = tableHeaderRows(state) > 0;

  return (
    <>
      <BarKey label={word("undo")} papKey="undo" off={undoDepth(state) === 0} onPress={() => run(undo)}>
        <BarIcon name="undo" />
      </BarKey>
      <BarKey label={word("redo")} papKey="redo" off={redoDepth(state) === 0} onPress={() => run(redo)}>
        <BarIcon name="redo" />
      </BarKey>
      <BarLine />
      <BarPick
        label="Paragraph style"
        value={kind}
        options={[
          { value: "paragraph", label: "Paragraph" },
          { value: "heading1", label: "Heading 1" },
          { value: "heading2", label: "Heading 2" },
          { value: "heading3", label: "Heading 3" },
          ...(kind === "other" ? [{ value: "other", label: "Other" }] : []),
        ]}
        onPick={(v) => run(v === "heading1" ? setHeading(1) : v === "heading2" ? setHeading(2) : v === "heading3" ? setHeading(3) : setParagraph)}
      />
      <BarKey label={word("bold")} papKey="bold" on={mark("strong")} onPress={() => run(toggleMark(m.strong!))}>
        <b>B</b>
      </BarKey>
      <BarKey label={word("italic")} papKey="italic" on={mark("em")} onPress={() => run(toggleMark(m.em!))}>
        <i>I</i>
      </BarKey>
      <BarKey label="Underline" on={mark("underline")} onPress={() => run(toggleMark(m.underline!))}>
        <u>U</u>
      </BarKey>
      <BarLine />
      <BarMenu
        label="Align"
        look="key"
        items={ALIGNS.map((a) => ({ label: `Align ${a.toLowerCase()}`, checked: a === align, run: () => run(setAlign(a)) }))}
      >
        <BarIcon name={ALIGN_ICON[align]} />
      </BarMenu>
      <BarKey label="Bulleted list" on={inList(state) === n.bullet_list} onPress={() => run(toggleList(n.bullet_list!))}>
        <BarIcon name="list" />
      </BarKey>
      <BarLine />
      {isInTable(state) ? (
        <BarMenu
          label="Table"
          look="key"
          items={[
            { label: "Add row below", run: () => run(addRowAfter) },
            { label: "Add column after", run: () => run(addColumnAfter) },
            { label: headers ? "No header row" : "Header row", run: () => run(setHeaderRows(headers ? 0 : 1)) },
            { label: "Delete row", separatorBefore: true, run: () => run(deleteRow) },
            { label: "Delete column", run: () => run(deleteColumn) },
            { label: "Delete table", run: () => run(deleteTable) },
          ]}
        >
          <BarIcon name="table" />
        </BarMenu>
      ) : (
        <BarKey label="Insert table" onPress={() => run(insertTable())}>
          <BarIcon name="table" />
        </BarKey>
      )}
      <BarKey label="Insert picture" onPress={onAddImage}>
        <BarIcon name="picture" />
      </BarKey>
    </>
  );
}

/** What Docs has under More beside the file's own commands. */
export function docMore(view: EditorView, onLink: () => void): BarItem[] {
  const run = runner(view);
  const state = view.state;
  const font = markAttr(state, m.font!, "font") as Font | null;
  const size = markAttr(state, m.size!, "pt") as number | null;
  const [r, g, b] = ["r", "g", "b"].map((part) => markAttr(state, m.color!, part) as number | null);
  const plain = r === null;
  const colour = COLOURS.find((c) => (c.rgb === null ? plain : c.rgb.r === r && c.rgb.g === g && c.rgb.b === b));
  return [
    { label: "Link", separatorBefore: true, run: onLink },
    {
      label: "Font",
      now: font ? FONT_LABEL[font] : "Default",
      items: [
        { label: "Default font", checked: font === null, run: () => run(setMark(m.font!, null)) },
        ...FONTS.map((f) => ({ label: FONT_LABEL[f], checked: f === font, run: () => run(setMark(m.font!, { font: f })) })),
      ],
    },
    {
      label: "Text size",
      now: size === null ? "Default" : String(size),
      items: [
        { label: "Default size", checked: size === null, run: () => run(setMark(m.size!, null)) },
        ...SIZES.map((s) => ({ label: String(s), checked: s === size, run: () => run(setMark(m.size!, { pt: s })) })),
      ],
    },
    {
      label: "Text colour",
      now: colour?.label ?? "Other",
      items: COLOURS.map((c) => ({ label: c.label, checked: c === colour, run: () => run(setMark(m.color!, c.rgb)) })),
    },
    { label: "Numbered list", run: () => run(toggleList(n.ordered_list!)) },
    { label: "Page break", run: () => run(insertPageBreak()) },
  ];
}

/** The row under the bar: a link's address while one is made, and the words
 * and width of the picture that is selected. */
export function DocStrip(p: {
  view: EditorView;
  linking: boolean;
  onLinked(): void;
  /** Words for what went wrong in the row. */
  onProblem(text: string): void;
}) {
  const [href, setHref] = useState("");
  const run = runner(p.view);
  const image = selectedImage(p.view.state);
  const leave = (e: KeyboardEvent) => {
    if (e.key !== "Escape") return;
    e.preventDefault();
    p.onLinked();
    p.view.focus();
  };

  const applyLink = () => {
    const target = linkFrom(href);
    if (target === null) {
      p.onProblem("A link must start with https:// or mailto:.");
      return;
    }
    run(setLink(target));
    p.onLinked();
    setHref("");
  };

  if (p.linking) {
    return (
      <div class="edstrip" role="group" aria-label="Link" onKeyDown={leave}>
        <input
          ref={focusOnce}
          aria-label="Link address"
          placeholder="https://… or mailto:…"
          maxLength={2000}
          value={href}
          onInput={(e) => setHref(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              applyLink();
            }
          }}
        />
        <button type="button" onClick={applyLink}>
          Link
        </button>
        <button
          type="button"
          onClick={() => {
            run(setLink(null));
            p.onLinked();
          }}
        >
          Remove link
        </button>
        <button
          type="button"
          onClick={() => {
            p.onLinked();
            p.view.focus();
          }}
        >
          Cancel
        </button>
      </div>
    );
  }
  if (!image) return null;
  const width = Number(image.node.attrs.widthPct);
  return (
    <div class="edstrip" role="group" aria-label="Picture" onKeyDown={leave}>
      <input
        aria-label="Picture description"
        placeholder="Describe the picture"
        maxLength={300}
        value={String(image.node.attrs.alt)}
        onChange={(e) => run(setImage({ alt: e.currentTarget.value }))}
      />
      <select aria-label="Picture width" value={String(width)} onChange={(e) => run(setImage({ widthPct: Number(e.currentTarget.value) }))}>
        {[...WIDTHS, ...(WIDTHS.includes(width) ? [] : [width])].map((w) => (
          <option key={w} value={String(w)}>
            {w}%
          </option>
        ))}
      </select>
    </div>
  );
}
