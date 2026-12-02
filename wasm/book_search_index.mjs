// Bounded native book-index admission. Text and destinations remain data;
// this module neither parses Markdown nor opens a chapter or external URL.
import { canonicalBookSourcePaths } from "./book_source_diagnostics.mjs";

export const BOOK_SEARCH_INDEX_MAX_BYTES = 32 * 1024 * 1024;
const MAX_CHAPTERS = 4096, MAX_ENTRIES = 250000;
const owned = new WeakSet();
const failure = () => Object.assign(new Error("The renderer returned an invalid or mismatched book search index."),
  { code: "INVALID_BOOK_SEARCH_INDEX" });
const invalid = () => { throw failure(); };
const wellFormed = value => {
  if (typeof value !== "string") return false;
  for (const scalar of value) {
    const code = scalar.codePointAt(0);
    if (code >= 0xd800 && code <= 0xdfff) return false;
  }
  return true;
};
const sourcePath = value => wellFormed(value) && value.length > 0 && value.length <= 4096
  && !/[\u0000-\u001f\u007f\\]/u.test(value)
  && !value.split("/").some(part => !part || part === "." || part === "..");

/** Decode a complete fmd-book-search-index-v1 payload. Expected source paths
 * are the host's captured chapter order, never a worker-supplied allow-list.
 * The result is immutable; callers may build their own search presentation.
 */
export function parseBookSearchIndex(bytes, expectedPaths) {
  if (!(bytes instanceof Uint8Array) || Object.prototype.toString.call(bytes.buffer) !== "[object ArrayBuffer]"
      || !bytes.byteLength || bytes.byteLength > BOOK_SEARCH_INDEX_MAX_BYTES) invalid();
  let value;
  try { value = JSON.parse(new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes)); }
  catch { invalid(); }
  if (!value || value.schema !== "fmd-book-search-index-v1" || !Array.isArray(value.chapters)
      || value.chapters.length < 1 || value.chapters.length > MAX_CHAPTERS) invalid();
  if (expectedPaths !== undefined) {
    expectedPaths = canonicalBookSourcePaths(expectedPaths, failure);
    if (expectedPaths.length !== value.chapters.length) invalid();
  }
  const paths = new Set(), pages = new Set();
  let count = 0;
  const chapters = value.chapters.map((chapter, i) => {
    if (!chapter || !sourcePath(chapter.source) || paths.has(chapter.source)
        || (expectedPaths !== undefined && chapter.source !== expectedPaths[i])
        || !wellFormed(chapter.title) || typeof chapter.page !== "string"
        || chapter.page.length > 255 || chapter.page.startsWith(".") || !/^[a-zA-Z0-9_~.-]+\.html$/.test(chapter.page)
        || ["index.html", "~fmd-search.html"].includes(chapter.page.toLowerCase())
        || pages.has(chapter.page.toLowerCase()) || !chapter.index
        || chapter.index.schema !== "fmd-search-index-v1" || !Array.isArray(chapter.index.entries)) invalid();
    paths.add(chapter.source); pages.add(chapter.page.toLowerCase());
    count += chapter.index.entries.length + 1; // Include each title-only row.
    if (count > MAX_ENTRIES) invalid();
    const entries = chapter.index.entries.map(entry => {
      if (!entry || !["heading", "paragraph", "code", "table", "definition", "math"].includes(entry.kind)
          || !wellFormed(entry.text) || !wellFormed(entry.anchor) || entry.anchor.length > 4096
          || /[\u0000-\u001f\u007f]/u.test(entry.anchor)
          || (entry.level !== undefined && (entry.kind !== "heading"
            || !Number.isInteger(entry.level) || entry.level < 1 || entry.level > 6))) invalid();
      return Object.freeze({ kind: entry.kind, ...(entry.level === undefined ? {} : { level: entry.level }),
        anchor: entry.anchor, text: entry.text });
    });
    return Object.freeze({ source: chapter.source, page: chapter.page, title: chapter.title,
      index: Object.freeze({ schema: "fmd-search-index-v1", entries: Object.freeze(entries) }) });
  });
  const result = Object.freeze({ schema: "fmd-book-search-index-v1", chapters: Object.freeze(chapters) });
  owned.add(result);
  return result;
}

// Reuse only this receiver's already-admitted immutable object. Custom adapters
// may instead provide bytes, which callers decode through the same public gate.
export function admittedBookSearchIndex(value, expectedPaths) {
  if (!owned.has(value)) return null;
  try {
    const paths = canonicalBookSourcePaths(expectedPaths, failure);
    return value.chapters.length === paths.length
      && value.chapters.every((chapter, index) => chapter.source === paths[index])
      ? value : null;
  } catch { return null; }
}
