// Compile only: tsc --noEmit --strict --target ES2022 --module NodeNext
// --moduleResolution NodeNext wasm/document_worker_types_test.mts
import { createWorkerRenderer, type DocumentOutput } from "@franken-suite/franken-markdown/document-worker";

const renderer = createWorkerRenderer({
  workerFactory: () => new Worker(new URL("./document_worker_entry.js", import.meta.url), { type: "module" }),
  maxPendingOperations: 2, maxPendingBytes: 16 * 1024 * 1024, maxOutputBytes: 1024,
});
const control = { signal: new AbortController().signal, timeoutMs: 1000 };
const pdf: DocumentOutput<"pdf"> = await renderer.renderPdf("# PDF", { pageNumbers: true, metadataEpochSeconds: 0 }, control);
const pdfExtension: "pdf" = pdf.extension;
await renderer.renderPdf("# Typeset", {
  typography: { homogeneous: true, antiriver: false, pareto: true },
  optimalPagination: true, strictPagination: true, microtype: "expansion", baselineGridPt: 13.125,
});
await renderer.renderHtml("# Compressed fonts", { htmlFontFormat: "woff2" });
await renderer.renderPdf("# Branded PDF", {
  running: { header: { image: { dest: "brand.svg", position: "right", heightPt: 24 }, left: "{title}" },
    footer: { center: "{page}", rule: true }, skipFirstPage: true },
  pdfImages: [{ destination: "brand.svg", bytes: new Uint8Array([1]) }],
}, control);
const svg: DocumentOutput<"svg"> = await renderer.render("svg", "# SVG", { maxWidthPt: 612 }, control);
const svgExtension: "svg" = svg.extension;
await renderer.renderHtml("# HTML", { customCss: "body{}", pdfImages: [{ destination: "a.png", bytes: new Uint8Array([1]) }] });
await renderer.renderEpub("# Book", { title: "Book", author: "Émile & Ada", lang: "en" });
await renderer.renderInteractiveHtml("# Editable", { fontScale: "lg" });
await renderer.renderInteractiveHtml("# Configured", {customCss: 'main{}', toc: true, tocDepth: 2,
  htmlFontFormat: 'woff2', pdfImages: [{destination: 'chart.png', bytes: new Uint8Array([1])}],
  fontAssets: [{slot: 'body-regular', bytes: new Uint8Array([2]), weight: 600}]});
// EPUB shares the existing host-owned resource input.
await renderer.renderEpub("# Book", { pdfImages: [] });
// @ts-expect-error EPUB has no PDF running bands.
await renderer.renderEpub("# Book", { running: { footer: { center: "{page}" } } });
// @ts-expect-error PDF renderer does not consume CSS.
await renderer.renderPdf("# PDF", { customCss: "body{}" });
// @ts-expect-error Generic dispatch retains the SVG option contract.
await renderer.render("svg", "# SVG", { author: "author" });
// @ts-expect-error Only the five single-document formats are available here.
await renderer.render("book-site", "source");
// @ts-expect-error Metadata timestamps are numbers, not bigint coercions.
await renderer.renderPdf("# PDF", { metadataEpochSeconds: 1n });
// @ts-expect-error Typography flags are booleans, not native token strings.
await renderer.renderPdf("# PDF", { typography: "pareto" });
// @ts-expect-error HTML font packaging has no effect on PDF.
await renderer.renderPdf("# PDF", { htmlFontFormat: "woff2" });
// @ts-expect-error Native pagination is PDF-only.
await renderer.renderHtml("# HTML", { optimalPagination: true });
// @ts-expect-error EPUB does not use the HTML font-container setting.
await renderer.renderEpub("# EPUB", { htmlFontFormat: "woff2" });
// @ts-expect-error Returned SVG extension is not a PDF extension.
const wrongExtension: "pdf" = svg.extension;
void [pdfExtension, svgExtension, wrongExtension];
renderer.dispose();

await renderer.renderHtml("# Full", { fontEmbedding: "full" });
await renderer.renderEpub("# Full", { fontEmbedding: "subset" });
await renderer.renderHtml("Term\n: Definition", { profile: "commonmark-gfm" });
await renderer.renderPdf("Term\n: Definition", { profile: "gfm-plus", pdfA: "2b" });
await renderer.renderSvg("Term\n: Definition", { profile: "commonmark-gfm" });
await renderer.renderEpub("Term\n: Definition", { profile: "gfm-plus" });
await renderer.publish("Term\n: Definition", [
  { format: "html", options: { profile: "commonmark-gfm" } },
  { format: "epub", options: { profile: "gfm-plus", author: "Émile & Ada" } },
]);
// @ts-expect-error Authoring profiles use canonical explicit names.
await renderer.renderPdf("Term\n: Definition", { profile: "gfm" });
// Matching lightweight editing bindings retain the explicitly selected dialect.
await renderer.renderInteractiveHtml("Term\n: Definition", { profile: "gfm-plus" });
// Matching lightweight editing bindings retain the palette as well as the dialect.
await renderer.renderInteractiveHtml("# Source", { appearance: "charcoal" });
await renderer.publish("# Source", [{format: "interactive-html", options: {
  appearance: "high-contrast-dark", profile: "commonmark-gfm", toc: true,
}}]);
// @ts-expect-error Editable documents use the canonical palette names.
await renderer.renderInteractiveHtml("# Source", { appearance: "sepia" });
// @ts-expect-error Native PDF keeps its own font subsetting policy.
await renderer.renderPdf("# PDF", { fontEmbedding: "full" });
// @ts-expect-error Font policies are explicit.
await renderer.renderEpub("# Full", { fontEmbedding: "guess" });

const comparison = await renderer.compare("before", "after", {
  oldName: "Original", newName: "Current", profile: "commonmark-gfm",
}, control);
const comparisonProfile: "commonmark-gfm" | "gfm-plus" | undefined = comparison.profile;
const htmlProfile: typeof comparisonProfile = comparison.html.profile;
const reportProfile: typeof comparisonProfile = comparison.report.profile;
void [comparisonProfile, htmlProfile, reportProfile];
// @ts-expect-error Comparison uses the same canonical profile names as rendering.
await renderer.compare("before", "after", { profile: "gfm" });
// @ts-expect-error Comparison does not acquire image resources.
await renderer.compare("before", "after", { pdfImages: [] });
// @ts-expect-error Receipt metadata is read-only.
comparison.profile = "gfm-plus";
