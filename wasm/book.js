// Shares initialization and the WASM instance with the main renderer entry.

import { createBookBindings } from "./book_session.mjs";
import { createBookSourceRename } from "./book_source_rename.mjs";
import { init } from "./franken_markdown.js";
import * as engine from "./pkg/franken_markdown.js";

const bindings = createBookBindings(async () => {
  await init();
  return engine.FmdBook;
});

export const createBook = bindings.createBook;
export const renderBookPdf = bindings.renderBookPdf;
export const verifyBookPdf = bindings.verifyBookPdf;
export const renderBookEpub = bindings.renderBookEpub;
export const renderBookSite = bindings.renderBookSite;
export const renderBookChapterPreview = bindings.renderBookChapterPreview;
export const checkBookLinks = bindings.checkBookLinks;
export const checkBookSourceDiagnostics = bindings.checkBookSourceDiagnostics;
export const buildBookSearchIndex = bindings.buildBookSearchIndex;
export const renameBookSource = createBookSourceRename(async () => {
  await init();
  return engine.renameBookSource;
});
export { parseBookLinkReport, parseBookChapterPreview, parseBookSourceDiagnosticsReport } from "./book_session.mjs";
export { parseBookPdfVerificationReport } from "./book_pdf_verification.mjs";
export { parseBookSearchIndex } from "./book_search_index.mjs";
