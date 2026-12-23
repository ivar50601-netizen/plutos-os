// Tells the host each change to the text, in order and one at a time.
import type { EditorChanged } from "../../gen/apps/EditorChanged";
import { appCall } from "@plutos/app/appbridge";
import { splitChunks } from "../docs/upload";
import type { Change } from "./surface";

export const NOT_TOLD = "Something went wrong, so your last changes aren't kept yet. Your text is still here. Try saving again.";

export class Sync {
  private waiting: Change[] = [];
  /** The host may have another text, and gets all of this one. */
  private stale = false;
  private going: Promise<void> | null = null;

  constructor(
    /** How long the host's text is. */
    private length: number,
    private readonly text: () => string,
    private readonly told: (unsaved: boolean) => void,
    private readonly failed: () => void,
  ) {}

  push(change: Change): void {
    this.waiting.push(change);
    if (!this.going) this.going = this.run();
  }

  /** Resolves once the host has everything, and fails if it can't be told. */
  async idle(): Promise<void> {
    if (this.stale) this.anew();
    while (this.going) await this.going;
    if (this.stale) throw new Error(NOT_TOLD);
  }

  anew(): void {
    this.stale = true;
    if (!this.going) this.going = this.run();
  }

  /** The host changed its text itself. */
  reset(length: number): void {
    this.length = length;
  }

  private async run(): Promise<void> {
    await Promise.resolve();
    while (this.stale || this.waiting.length > 0) {
      const all = this.stale;
      try {
        if (all) await this.again();
        else await this.tell(this.waiting.shift() as Change);
      } catch {
        this.stale = true;
        if (!all) continue;
        this.failed();
        break;
      }
    }
    this.going = null;
  }

  private async tell({ at, del, ins }: Change): Promise<void> {
    const pieces = splitChunks(ins);
    if (pieces.length > 1) {
      // The old text goes last: a copy the host keeps on the way lacks nothing.
      for (const piece of pieces) {
        await this.change(at, 0, piece);
        at += piece.length;
      }
      ins = "";
    }
    if (pieces.length < 2 || del > 0) await this.change(at, del, ins);
  }

  private async change(at: number, del: number, text: string): Promise<void> {
    const r = (await appCall({ call: "editor_change", args: { at, del, text } })) as EditorChanged;
    this.length += text.length - del;
    if (r.len !== this.length) throw new Error("the host has another text");
    if (this.waiting.length === 0) this.told(r.unsaved);
  }

  /** The host has another text: puts all of this one before it, then takes the other out. */
  private async again(): Promise<void> {
    this.waiting = [];
    this.stale = false;
    const text = this.text();
    const now = (await appCall({ call: "editor_change", args: { at: 0, del: 0, text: "" } })) as EditorChanged;
    this.length = now.len;
    await this.tell({ at: 0, del: 0, ins: text });
    await this.change(text.length, now.len, "");
  }
}
