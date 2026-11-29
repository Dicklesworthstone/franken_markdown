import { createRenderer, searchIndex, type FmdSearchIndex, type FmdSearchOptions } from "./franken_markdown.js";
import { createWorkerRenderer, SEARCH_INDEX_REPORT_LIMIT } from "./document-worker.js";

const options: FmdSearchOptions = { fullContent: true, profile: "gfm-plus" };
const report: FmdSearchIndex = await searchIndex("# Guide", options);
const coverage: true | undefined = report.fullContent;
const renderer = await createRenderer();
await renderer.searchIndex("legacy");
await renderer.searchIndex("full", { fullContent: true, profile: "commonmark-gfm" });
const worker = createWorkerRenderer({ maxOutputBytes: SEARCH_INDEX_REPORT_LIMIT });
const result: FmdSearchIndex = await worker.searchIndex("source", options,
  { signal: new AbortController().signal, timeoutMs: 1000 });
for (const entry of result.entries) {
  const text: string = entry.text;
  const anchor: string = entry.anchor;
  void [text, anchor];
}
// @ts-expect-error coverage is boolean
await searchIndex("source", { fullContent: "all" });
// @ts-expect-error search does not accept rendering/resource grants
await searchIndex("source", { allowRawHtml: true });
// @ts-expect-error unknown dialects cannot select a grammar
await worker.searchIndex("source", { profile: "gfm" });
// @ts-expect-error coverage is a receipt, not a mutable option
report.fullContent = true;
// @ts-expect-error search is not a render format
await worker.render("search", "source");
worker.dispose();
void coverage;

