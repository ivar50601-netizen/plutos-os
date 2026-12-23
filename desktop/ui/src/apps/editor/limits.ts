// The host has the same (app-host/src/apps/editor.rs); editor_size.spec.ts measures them.
/** Bytes of UTF-8. */
export const MAX_TEXT = 10 * 1024 * 1024;
/** Characters in one line. */
export const MAX_LINE = 100_000;
/** WebKit can't place anything much further down than 33 million pixels: this many rows, with room to zoom. */
export const MAX_LINES = 500_000;
