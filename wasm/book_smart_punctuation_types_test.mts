// Compile-only checks for the public source-aware book contract.
import {
  createBook, renderBookPdf, renderBookEpub, renderBookSite, renderBookChapterPreview,
  verifyBookPdf, checkBookLinks, checkBookSourceDiagnostics, buildBookSearchIndex,
  renameBookSource, type BookFile, type BookOptions, type BookSession,
} from "./book.js";
import { createBookWorker } from "./book-worker.js";
import { renderBookPdf as rootPdf, renderBookSite as rootSite,
  type FmdBookSourceOptions } from "./franken_markdown.js";

const files: readonly BookFile[] = [{ path: "one.md", source: "# One--two" }];
const options: BookOptions = {
  smartPunctuation: true, profile: "commonmark-gfm",
  includeSources: [{ path: "part.txt", source: '"Included"...' }],
};
const source: FmdBookSourceOptions = { smartPunctuation: true, expandIncludes: false };
const book = await createBook(files, options);
const active: boolean = book.smartPunctuation;
const same: BookSession = book.setSmartPunctuation(false).setSmartPunctuation(true);
const receipts: (true | undefined)[] = [
  book.renderPdf().smartPunctuation,
  book.renderEpub().smartPunctuation,
  book.renderSite().smartPunctuation,
  book.renderChapterPreview(0).smartPunctuation,
  book.verifyPdf().smartPunctuation,
  book.validateLinks().smartPunctuation,
  book.sourceDiagnostics().smartPunctuation,
  book.searchIndex().smartPunctuation,
  (await renderBookPdf(files, options)).smartPunctuation,
  (await renderBookEpub(files, options)).smartPunctuation,
  (await renderBookSite(files, options)).smartPunctuation,
  (await renderBookChapterPreview(files, 0, options)).smartPunctuation,
  (await verifyBookPdf(files, options)).smartPunctuation,
  (await checkBookLinks(files, options)).smartPunctuation,
  (await checkBookSourceDiagnostics(files, options)).smartPunctuation,
  (await buildBookSearchIndex(files, options)).smartPunctuation,
  (await rootPdf(files, source)).smartPunctuation,
  (await rootSite(files, source)).smartPunctuation,
];
const worker = createBookWorker({ retainBook: true });
receipts.push((await worker.render(files, "pdf", options)).smartPunctuation);
receipts.push((await worker.render(files, "chapter-preview", options)).smartPunctuation);
receipts.push((await worker.render(files, "links", options)).smartPunctuation);
receipts.push((await worker.render(files, "diagnostics", options)).smartPunctuation);
receipts.push((await worker.render(files, "search-index", options)).smartPunctuation);
receipts.push((await worker.render(files, "pdf-verification", options)).smartPunctuation);

// @ts-expect-error The source policy must be a boolean, never a truthy string.
await createBook(files, { smartPunctuation: "true" });
// @ts-expect-error Null is not a source policy.
await rootSite(files, { smartPunctuation: null });
// @ts-expect-error The source policy getter is immutable; use the transaction.
book.smartPunctuation = false;
// @ts-expect-error Native reparsing is synchronous, not a queued Promise.
book.setSmartPunctuation(true).then(() => {});
// @ts-expect-error A source update cannot silently change source parsing policy.
book.updateSources(files, { smartPunctuation: false });
// @ts-expect-error Export-local PDF settings cannot mutate retained source policy.
book.renderPdf({ smartPunctuation: false });
// @ts-expect-error Original-source rename does not accept a rendering transform.
await renameBookSource(files, "one.md", "two.md", { smartPunctuation: true });
// @ts-expect-error One-shot source options require booleans too.
await rootPdf(files, { smartPunctuation: 1 });

book.dispose();
worker.dispose();
void [active, same, receipts];
