import type { FmdAppearance, FmdAuthoringProfile, FmdDiagnostic, FmdPdfPage, FmdPdfRunningImage, FmdPdfVerificationReport } from "./franken_markdown.js";

/** One chapter. Array order is reading order; paths are book-relative. */
export interface BookFile {
  path: string;
  source: string;
}
export type BookAssetBytes = Uint8Array | ArrayBuffer | ArrayBufferView;
export type BookFontSlot =
  | "body-regular"
  | "body-bold"
  | "body-italic"
  | "body-bold-italic"
  | "mono-regular";

export interface BookImage {
  /** For guide/start.md using figure.svg, supply guide/figure.svg. */
  destination: string;
  bytes: BookAssetBytes;
}

export interface BookFont {
  slot: BookFontSlot;
  bytes: BookAssetBytes;
  /** Integer CSS weight, 1..=1000. */
  weight?: number;
}

/** Template text is bounded to 4096 UTF-8 bytes per slot. */
export interface BookRunningBand {
  left?: string;
  center?: string;
  right?: string;
  rule?: boolean;
  /** Image dest is a book-root key from options.images. Requires a matching
   * FmdBook.setPdfOptionsWithRunningImages binding; older packages reject it. */
  image?: FmdPdfRunningImage;
}
export interface BookRunningContent {
  header?: BookRunningBand;
  footer?: BookRunningBand;
  /** Also suppresses the pageNumbers footer on the first page. */
  skipFirstPage?: boolean;
}

export interface BookOptions {
  /** Authoring dialect for publication, previews, links and parser diagnostics.
   * Omitted preserves the extension-enabled default. Selected before includes and source parsing;
   * explicit values require matching FmdBook source-profile constructors. */
  profile?: FmdAuthoringProfile;
  /** Parse prose punctuation from original chapter/include source. False or
   * omission preserves literal punctuation. True requires matching source-aware
   * constructors; escapes, code, URLs and diagnostic byte ranges are preserved. */
  smartPunctuation?: boolean;
  /** Expand includes in Rust (default true). False preserves literal source. */
  expandIncludes?: boolean;
  /** Explicit include-only UTF-8 files; never chapters or EPUB spine items.
   * Paths are literal, case-sensitive, relative to the logical book root.
   * Chapters and resources share the 4096-source and 64 MiB text/path limits.
   * Resources are snapshotted before initialization or worker transfer.
   * Requires expandIncludes; no filesystem or network lookup is performed.
   */
  includeSources?: readonly BookFile[];
  title?: string;
  /** PDF author metadata. */
  author?: string;
  lang?: string;
  font?: "sans" | "serif";
  darkMode?: "auto" | "disabled" | "light" | "system";
  /** Shared rendered palette; omission preserves legacy behavior. Explicit auto
   * also requires FmdBook.setAppearance. Independent of font, page geometry,
   * spacing and the legacy darkMode setting. */
  appearance?: FmdAppearance;
  /** Replacement HTML/EPUB CSS; the empty string is preserved. */
  customCss?: string;
  /** Finite, positive numeric scale. String presets are not accepted here. */
  fontScale?: number;
  toc?: boolean;
  pageNumbers?: boolean;
  /** Chapter-aware PDF/A-2b emission, not conformance certification. Default off.
   * Requires FmdBook.renderPdfArchival in the matching WASM package. Includes,
   * chapter navigation, images/fonts and paper settings use the same book.
   * EPUB/site/HTML preview bytes are unaffected by this PDF-only policy. */
  pdfA?: "off" | "2b";
  /** Apply the native archival writer's strict policy; requires pdfA: "2b".
   * Independent of publication strictLinks. Failures never downgrade to PDF. */
  pdfAStrict?: boolean;
  /** Comma-separated homogeneous, antiriver, pareto, optimal-pagination,
   * strict-pagination, footnote-backlinks, split-footnotes, theme-spacing, protrusion or expansion.
   * line-height=1..4 and table-padding-x/table-padding-y=0..8 set literal PDF
   * spacing and imply theme-spacing. Unknown/invalid tokens fail before WASM initialization.
   * Requires FmdBook.setPdfOptions; old packages fail explicitly.
   */
  typography?: string;
  optimalPagination?: boolean;
  /** Require exact final PDF page breaking; implies optimal pagination.
   * False/omitted keeps existing behavior. Refusals carry a PAGINATION_* code;
   * older native token parsers reject this policy instead of dropping it. */
  strictPagination?: boolean;
  /** Link PDF note numbers back to their first citation. Default false. */
  footnoteBacklinks?: boolean;
  /** Continue long text notes across page feet. Default false.
   * Supports optimal/strict pagination and baseline grids. Exactness covers body
   * boundaries and admitted paragraph shapes under the fixed note-allocation
   * policy; bounded search failures retain baseline shapes with diagnostics.
   * Exact note-prose splits retain at least two measured rows in each fragment
   * and its remaining tail; whole one-line paragraphs remain legal.
   * Requires a matching WASM package; older token
   * parsers fail explicitly. */
  splitFootnotes?: boolean;
  /** An explicit mode overrides microtype tokens in typography. */
  microtype?: "off" | "protrusion" | "expansion" | "all";
  /** Compatibility shortcut, applied after microtype. */
  microtypeProtrusion?: boolean;
  /** Body size in points, 6..=24. */
  baseFontSize?: number;
  /** Heading ratio, 1.05..=2. */
  headingScale?: number;
  /** Table size in points, 5..=24. */
  tableFontSize?: number;
  /** In-content TOC depth, integer 1..=6; also applies to HTML. */
  tocDepth?: number;
  /** Adaptive target, integer 1..=4294967295; not a hard page-count guarantee. */
  fitToPages?: number;
  /** Opt-in body baseline spacing in points, 1..144, rounded to 0.001 pt.
   * Omitted/0 disables. Incompatible with fitToPages. Requires the additive
   * FmdBook.setBaselineGridPt method; older packages fail before construction.
   * Retained source updates and export-local page overrides preserve the grid. */
  baselineGridPt?: number;
  codeLineNumbers?: boolean;
  /** Nonnegative safe-integer epoch; no ambient clock is read. */
  metadataEpochSeconds?: number;
  running?: BookRunningContent;
  /** Complete OpenType fonts for HTML/EPUB and previews. Default subset.
   * Requires FmdBook.setFontEmbedding; PDF/source revisions are unchanged. */
  fontEmbedding?: "subset" | "full";
  /** HTML-site font container only; EPUB keeps its source font package. */
  htmlFontFormat?: "ttf" | "woff1" | "woff2";
  /** Default paper/margins for PDF exports only; HTML/EPUB are unaffected.
   * Uses the single-document point-based geometry contract. Captured before
   * asynchronous initialization or worker transfer, with no host references.
   * An explicit page requires FmdBook.renderPdfWithPage in the WASM package;
   * unsupported packages fail rather than silently using the wrong paper.
   */
  page?: FmdPdfPage;
  images?: readonly BookImage[];
  /** Explicit host faces apply to PDF/HTML and opt EPUB into shared TrueType
   * subsets across all chapters. Missing slots then use bundled faces.
   * EPUB custom CSS stays verbatim and can override generated font families.
   * With no supplied faces, EPUB retains its historical font-free output.
   * Requires a matching rebuilt Rust/WASM renderer; no external font fetches.
   */
  fontAssets?: readonly BookFont[];
}

export interface BookOutput {
  /** Present only after the native parsed book acknowledged this policy. */
  readonly smartPunctuation?: true;
  /** Explicit appearance preset applied by the native renderer. */
  readonly appearance?: FmdAppearance;
  /** Present after the native renderer applied an explicit authoring dialect. */
  readonly profile?: FmdAuthoringProfile;
  /** Successful complete-font export receipt; omitted on PDF and subsets. */
  readonly fontEmbedding?: "full";
  readonly format: "book-pdf" | "book-epub" | "book-site";
  readonly mimeType: "application/pdf" | "application/epub+zip" | "application/zip";
  readonly extension: "pdf" | "epub" | "zip";
  /** Original chapter plus include-source UTF-8 bytes, counted once each. */
  readonly sourceLength: number;
  /** An owned binary output, valid after session disposal. */
  readonly bytes: Uint8Array;
  /** PDF findings from the layout that produced these bytes. An empty array
   * means the renderer reported no findings; absence means the older native
   * package cannot report them (or this is a non-PDF export). Document-scoped
   * findings have start=end=0. Parser findings remain sourceDiagnostics().
   * Truncated reports include book_render_diagnostics_truncated explicitly.
   * Available after native-handle disposal and retained worker cache hits. */
  readonly diagnostics?: readonly Readonly<FmdDiagnostic>[];
  /** Present on archival PDF output only. Records requested emission settings,
   * NOT independent PDF/A validation or certification. */
  readonly pdfA?: "2b";
  readonly pdfAStrict?: boolean;
  blob(): Blob;
  filename(baseName?: string): string;
}

/** A committed source transaction. Counts describe native parser work, not
 * rendered-output invalidations. Source changes may reparse no chapters when
 * only unused resources or unselected include ranges change. */
export interface BookSourceUpdate {
  readonly revision: number;
  readonly sourceLength: number;
  readonly chapterCount: number;
  readonly changedSources: number;
  /** Strictly increasing, zero-based indexes in the unchanged reading order. */
  readonly reparsedChapters: readonly number[];
}
export interface BookSourceUpdateOptions {
  /** Expected source revision, integer 0..=4294967295. Omitted means capture the
   * current revision at call entry. Supply explicitly for asynchronously
   * prepared edits; stale requests fail without replacing any source. */
  expectedRevision?: number;
}

/** Receipt for replacing the complete ordered chapter/include source set. */
export interface BookSourceSetUpdate {
  readonly revision: number;
  readonly sourceLength: number;
  readonly chapterCount: number;
  readonly resourceCount: number;
  readonly changed: boolean;
  /** Changed sets rebuild every chapter against the new map; exact no-ops
   * retain the AST and report zero. Use updateSources for selective parsing. */
  readonly reparsedChapterCount: number;
}
export interface BookSourceSetOptions extends BookSourceUpdateOptions {
  /** The COMPLETE next include-only capture. Omitted/undefined means empty,
   * not retain previous resources. Requires an expanding book. Chapter and
   * resource paths/text together are limited to 4096 sources and 64 MiB. */
  includeSources?: readonly BookFile[];
}

/** Parsed WASM book. Dispose in a finally block when repeated exports finish. */
export interface BookSession {
  /** The active source parse policy, also retained by source replacements. */
  readonly smartPunctuation: boolean;
  /** Atomically reparse retained source with a different punctuation policy.
   * Keeps sourceRevision unchanged; source bytes and supplied assets are retained.
   * A rejected rebuild preserves the previous book. Requires matching WASM. */
  setSmartPunctuation(enabled: boolean): BookSession;
  readonly chapterCount: number;
  /** Original chapter plus include-source UTF-8 bytes, counted once each. */
  readonly sourceLength: number;
  /** Starts at zero; advances once per changed source batch. Exact no-ops,
   * assets and presentation edits do not advance it. Throws on old WASM. */
  readonly sourceRevision: number;
  /** Atomically replace existing chapter/include sources, preserving all render
   * settings/assets and unchanged parsed chapters. No source is added, removed,
   * renamed or reordered. Expansion policy is fixed by createBook options.
   * Synchronous: no Promise, worker queue or cancellation is implied.
   * Rejects bad input/stale revisions/includes while preserving the last book.
   * A malformed successful native report instead disposes the session because
   * its committed source state cannot safely be verified.
   */
  updateSources(files: readonly BookFile[], options?: BookSourceUpdateOptions): BookSourceUpdate;
  /** Replace the COMPLETE ordered chapter list and include-only capture.
   * Supports adding/removing/renaming/reordering selected sources while keeping
   * settings, assets and PDF page defaults. Does not write/delete host files or
   * rewrite source links. Expansion policy is fixed at createBook time.
   * Shares optimistic revisions and the admission guard with updateSources.
   * Rejections keep the previous book; an unverifiable successful native
   * receipt instead disposes it. Old WASM throws UNSUPPORTED_BOOK_SOURCE_SET.
   * Synchronous: no worker queue, Promise or cancellation is implied.
   */
  replaceSources(files: readonly BookFile[], options?: BookSourceSetOptions): BookSourceSetUpdate;
  setImage(destination: string, bytes: BookAssetBytes): BookSession;
  setFont(slot: BookFontSlot, bytes: BookAssetBytes, weight?: number): BookSession;
  /** Synchronous rendering after asynchronous session creation. An optional
   * page overrides only this export, without reparsing or changing defaults.
   * Omitted/undefined page uses BookOptions.page; page: {} requests Letter
   * with 72-point margins. pdfA/pdfAStrict also override this export only;
   * explicit pdfA:"off" disables inherited strictness unless explicitly supplied.
   * Unsupported archival bindings and strict failures never fall back to PDF.
   */
  renderPdf(options?: Pick<BookOptions, "page" | "pdfA" | "pdfAStrict">): BookOutput;
  /** Verify actual assembled PDF layout, navigation and pagination using the
   * same retained settings/assets and export-local overrides as renderPdf.
   * Synchronous; use the worker pdf-verification route for cancellation.
   * Requires FmdBook.verifyPdf; older packages fail explicitly. No source
   * mutation, PDF download or independent archival certification is implied. */
  verifyPdf(options?: Pick<BookOptions, "page" | "pdfA" | "pdfAStrict">): BookPdfVerificationOutput;
  renderEpub(): BookOutput;
  renderSite(): BookOutput;
  /** Whether this live WASM book implements the additive chapter-preview ABI. */
  readonly supportsChapterPreview: boolean;
  /** Render only the selected zero-based chapter (default 0), with a complete
   * ordered navigation map. Synchronous; no ZIP, worker, or cancellation is
   * implied. Requires rebuilt WASM; old packages fail explicitly rather than
   * rendering the whole site. The bounded JSON reply is checked against the
   * requested index and chapter count. HTML is not sanitized for host insertion.
   */
  renderChapterPreview(selected?: number): BookChapterPreviewOutput;
  /** Full reader-visible index of the current expanded AST. Includes code,
   * tables, mathematics and referenced notes, with real HTML destinations.
   * No pages/assets are rendered or loaded. Synchronous; use worker search-index
   * for cancellation. Old WASM fails with UNSUPPORTED_BOOK_SEARCH_INDEX. */
  searchIndex(): BookSearchIndexOutput;
  /** Check local HTML navigation on the retained AST without rendering pages. */
  validateLinks(): BookLinksOutput;
  /** Retained parser warnings for the exact expanded/rebased chapter text.
   * No reparsing, rendering or asset access. Old WASM fails with
   * UNSUPPORTED_BOOK_SOURCE_DIAGNOSTICS instead of reporting a clean book. */
  sourceDiagnostics(): BookSourceDiagnosticsOutput;
  /** Idempotent. All subsequent operations except dispose throw. */
  dispose(): void;
}

/** Expand selected sources and parse once. Uses the main renderer's shared init. */
export function createBook(files: readonly BookFile[], options?: BookOptions): Promise<BookSession>;
/** One-shot exports always dispose their WASM book, including on failure. */
export function renderBookPdf(
  files: readonly BookFile[],
  options?: BookOptions,
): Promise<BookOutput>;
/** Create, verify and dispose one configured book, including on failure. */
export function verifyBookPdf(
  files: readonly BookFile[], options?: BookOptions,
): Promise<BookPdfVerificationOutput>;
export function renderBookEpub(
  files: readonly BookFile[],
  options?: BookOptions,
): Promise<BookOutput>;
export function renderBookSite(
  files: readonly BookFile[],
  options?: BookOptions,
): Promise<BookOutput>;

export interface BookSourceDiagnostic {
  readonly code: string;
  readonly severity: "warning" | "error";
  /** UTF-8 byte offsets in the expanded/rebased chapter, not include files. */
  readonly start: number;
  readonly end: number;
  readonly message: string;
  /** Original-source attribution. Absent in older generated packages. */
  readonly source?: BookSourceLocation;
}
export interface BookSourceRange {
  readonly path: string;
  /** Half-open UTF-8 bytes in the original selected source, not UTF-16 offsets. */
  readonly start: number;
  readonly end: number;
  /** A rewritten token has no one-to-one interior byte mapping. A generated
   * separator addresses a zero-width source boundary. */
  readonly kind: "exact" | "rewritten" | "generated";
}
export type BookSourceLocation =
  | Readonly<{ status: "mapped"; ranges: readonly BookSourceRange[] }>
  | Readonly<{ status: "unavailable"; reason: string }>;
export interface BookSourceDiagnosticsReport {
  readonly schema: "fmd-book-source-diagnostics-v1";
  readonly coordinateSpace: "expanded_chapter";
  readonly chapters: readonly Readonly<{
    path: string;
    sourceBytes: number;
    diagnostics: readonly BookSourceDiagnostic[];
  }>[];
  readonly summary: Readonly<{ chapters: number; diagnostics: number }>;
}
export interface BookSourceDiagnosticsOutput {
  readonly smartPunctuation?: true;
  readonly format: "book-diagnostics";
  readonly mimeType: "application/json";
  readonly extension: "json";
  readonly sourceLength: number;
  readonly bytes: Uint8Array;
  blob(): Blob;
  filename(baseName?: string): string;
}
/** Source-only parsing check with guaranteed session disposal. Authoring profile,
 * punctuation and include policy are captured; image/font/presentation properties are not read. Reports contain
 * complete diagnostics for at most 4096 chapters/diagnostics in 4 MiB, plus a
 * separate 2 MiB original-source metadata allowance (6 MiB total). */
export function checkBookSourceDiagnostics(
  files: readonly BookFile[], options?: BookOptions,
): Promise<BookSourceDiagnosticsOutput>;
/** Verify bounded report data and totals; optionally bind chapter identity and
 * order to canonical paths. Validates native original-source metadata without
 * parsing Markdown or reconstructing include locations in JavaScript. */
export function parseBookSourceDiagnosticsReport(
  bytes: Uint8Array, expectedPaths?: readonly string[],
): BookSourceDiagnosticsReport;

export interface BookLinkFinding {
  readonly code:
    | "missing_chapter"
    | "missing_anchor"
    | "ambiguous_anchor"
    | "invalid_fragment"
    | "invalid_local_destination"
    | "missing_footnote";
  readonly destination: string;
  readonly message: string;
  /** Native-proven original chapter/include attribution. Older packages omit
   * this field. A containing block does not identify an editable URL token. */
  readonly source?: BookLinkSourceLocation;
}
export type BookLinkSourceLocation =
  | Readonly<{ status: "mapped"; precision: "destination" | "block"; ranges: readonly BookSourceRange[] }>
  | Readonly<{ status: "unavailable"; reason: string }>;
export interface ChapterLinkReport {
  readonly path: string;
  readonly checked: number;
  readonly external: number;
  readonly unchecked: number;
  readonly findings: readonly BookLinkFinding[];
}
export interface BookLinkReport {
  readonly schema: "fmd-book-link-report-v1";
  readonly scope: "expanded-html-navigation";
  readonly chapters: readonly ChapterLinkReport[];
  readonly summary: Readonly<{
    chapters: number;
    checked: number;
    external: number;
    unchecked: number;
    findings: number;
  }>;
}
export interface BookSearchIndex {
  readonly schema: "fmd-book-search-index-v1";
  readonly chapters: readonly {
    readonly source: string;
    readonly page: string;
    readonly title: string;
    readonly index: {
      readonly schema: "fmd-search-index-v1";
      readonly entries: readonly {
        readonly kind: "heading" | "paragraph" | "code" | "table" | "definition" | "math";
        readonly level?: number;
        readonly anchor: string;
        readonly text: string;
      }[];
    };
  }[];
}
export interface BookSearchIndexOutput {
  readonly smartPunctuation?: true;
  readonly format: "book-search-index";
  readonly mimeType: "application/json";
  readonly extension: "json";
  readonly sourceLength: number;
  readonly profile?: BookOptions["profile"];
  /** Complete UTF-8 JSON, bounded to 32 MiB and 250,000 entries including titles. */
  readonly bytes: Uint8Array;
  blob(): Blob;
  filename(baseName?: string): string;
}
/** Expand selected sources and index with guaranteed disposal. Only profile, smartPunctuation,
 * includeSources and expandIncludes are read; assets/settings are not loaded.
 * An unsupported native package fails explicitly without rendering the site. */
export function buildBookSearchIndex(
  files: readonly BookFile[],
  options?: BookOptions,
): Promise<BookSearchIndexOutput>;
/** Admit and freeze the complete native index, optionally binding chapter order
 * to the host's captured source paths. No Markdown parser or navigation. */
export function parseBookSearchIndex(
  bytes: Uint8Array,
  expectedPaths?: readonly string[],
): BookSearchIndex;

export interface BookLinksOutput {
  readonly smartPunctuation?: true;
  readonly format: "book-links";
  readonly mimeType: "application/json";
  readonly extension: "json";
  readonly sourceLength: number;
  /** UTF-8 fmd-book-link-report-v1 JSON. The base report is bounded to 4 MiB;
   * optional original-source metadata has its own 2 MiB allowance. */
  readonly bytes: Uint8Array;
  blob(): Blob;
  filename(baseName?: string): string;
}
/** Expand and check with guaranteed disposal. Only profile, smartPunctuation, includeSources and
 * expandIncludes are used; fonts, images and presentation settings are ignored.
 * Use the worker "links" route for cancellation of synchronous Rust work. */
export function checkBookLinks(
  files: readonly BookFile[],
  options?: BookOptions,
): Promise<BookLinksOutput>;
/** Validate report bytes against canonical, normalized chapter paths in reading
 * order. Recomputes totals and freezes the result. Does not parse Markdown. */
export function parseBookLinkReport(
  bytes: Uint8Array,
  expectedPaths: readonly string[],
): BookLinkReport;

export interface BookPdfVerificationDestination {
  readonly chapter: string;
  /** Canonical chapter target or original note label. */
  readonly destination: string;
  /** Parser-decoded target before chapter canonicalization, or explicit null
   * when bounded capture/ownership is unavailable. Original spelling belongs
   * to source ranges, including rebased include targets. */
  readonly parsedDestination: string | null;
  readonly kind: "link" | "footnote" | "footnote_backreference";
  readonly source: BookLinkSourceLocation & Readonly<{ precision: "destination" | "block" }>;
  readonly status: "resolved" | "unresolved" | "unchecked";
  /** One-based physical page and bottom-origin points, or null for unbound
   * references. External URLs/resources are unchecked; no network is used. */
  readonly page: number | null;
  readonly y: number | null;
}
export interface BookPdfPaginationFailure {
  readonly code: "budget_exceeded" | "infeasible" | "invalid_input" | "cost_overflow" | "invalid_plan";
  readonly detail: string;
}
export interface BookPdfVerificationReport {
  readonly schema: "fmd-book-pdf-verification-v1";
  readonly scope: "assembled-pdf-publication";
  /** Complete report from the chapter-aware writer's actual positioned text. */
  readonly layout: FmdPdfVerificationReport;
  /** Source navigation retains its separate expanded-HTML scope; dormant PDF
   * notes can add findings in layout/destinations without changing this member. */
  readonly navigation: BookLinkReport;
  readonly destinations: readonly BookPdfVerificationDestination[];
  readonly pagination: Readonly<{
    requestedOptimal: boolean;
    strategy: "greedy" | "exact_height" | "relaxed_height" | "legacy";
    fallback: BookPdfPaginationFailure | null;
    paragraphVariants: Readonly<{
      status: "not_requested" | "unsupported_typography" | "unprepared_footnotes" |
        "continued_footnotes" | "no_alternatives" | "planned" | "rejected";
      attemptedParagraphs: number;
      limitedParagraphs: number;
      offeredParagraphs: number;
      selectedAlternatives: number;
      paragraphItemLimit: boolean;
      retainedLineLimit: boolean;
      measurementWorkLimit: boolean;
      candidateStateLimit: boolean;
      failure: BookPdfPaginationFailure | null;
    }>;
  }>;
}
export interface BookPdfVerificationOutput {
  readonly smartPunctuation?: true;
  /** Explicit appearance preset used for the verified layout. */
  readonly appearance?: FmdAppearance;
  readonly format: "book-pdf-verification";
  readonly mimeType: "application/json";
  readonly extension: "json";
  readonly sourceLength: number;
  readonly profile?: FmdAuthoringProfile;
  /** Requested emission policy, not independent PDF/A certification. */
  readonly pdfA?: "2b";
  readonly pdfAStrict?: boolean;
  /** Complete owned UTF-8 report, at most 8 MiB; never truncated. */
  readonly bytes: Uint8Array;
  blob(): Blob;
  filename(baseName?: string): string;
}
/** Validate complete native report bytes and freeze the result. Optional
 * chapter paths bind identity/order after native-compatible normalization of
 * logical dot segments and backslashes. Does not parse Markdown or certify
 * a PDF standard. The original report digest is retained unchanged. */
export function parseBookPdfVerificationReport(
  bytes: Uint8Array, expectedPaths?: readonly string[],
): BookPdfVerificationReport;

/** Metadata for every chapter, in Rust-defined reading order. */
export interface BookChapterPreviewPage {
  readonly path: string;
  readonly source: string;
  readonly title: string;
}
export interface BookChapterPreview {
  readonly schema: "fmd-book-chapter-preview-v1";
  readonly selected: number;
  readonly pages: readonly BookChapterPreviewPage[];
  /** Only the selected chapter's HTML; untrusted content requiring isolation. */
  readonly html: string;
}
export interface BookChapterPreviewOutput {
  readonly smartPunctuation?: true;
  /** Explicit appearance preset applied to the selected chapter. */
  readonly appearance?: FmdAppearance;
  /** Explicit authoring dialect applied to the selected chapter. */
  readonly profile?: FmdAuthoringProfile;
  /** Successful complete-font preview receipt; omitted for subsets. */
  readonly fontEmbedding?: "full";
  readonly format: "book-chapter-preview";
  readonly mimeType: "application/json";
  readonly extension: "json";
  readonly sourceLength: number;
  /** Owned UTF-8 fmd-book-chapter-preview-v1 JSON, valid after disposal. */
  readonly bytes: Uint8Array;
  blob(): Blob;
  filename(baseName?: string): string;
}
/** Create a book, render one chapter, and dispose even when rendering fails. */
export function renderBookChapterPreview(
  files: readonly BookFile[],
  selected?: number,
  options?: BookOptions,
): Promise<BookChapterPreviewOutput>;
/** Validate bounded UTF-8 JSON and optionally bind it to a requested index and
 * count. Allows 4096 metadata entries, 8 MiB selected HTML, 64 MiB wire bytes.
 * Returns deeply frozen metadata. Does not sanitize or execute the HTML. */
export function parseBookChapterPreview(
  bytes: Uint8Array,
  expectedSelected?: number,
  expectedCount?: number,
): BookChapterPreview;

/** An immutable, complete source-only rename plan. The native parser and
 * expander own every reference edit; no disk paths or resource keys are moved. */
export interface BookSourceRenameReport {
  readonly schema: "fmd-book-source-rename-v1";
  readonly oldPath: string;
  readonly newPath: string;
  readonly files: readonly Readonly<BookFile>[];
  readonly includeSources: readonly Readonly<BookFile>[];
  /** Sources whose path or exact source text changed, independently checked. */
  readonly changedSourceCount: number;
  /** Native destination/include token edits, excluding the source path itself. */
  readonly editCount: number;
}
export interface BookSourceRenameOutput {
  readonly format: "book-source-rename";
  readonly mimeType: "application/json";
  readonly extension: "json";
  readonly sourceLength: number;
  readonly bytes: Uint8Array;
  readonly report: BookSourceRenameReport;
  blob(): Blob;
}
export interface BookSourceRenameOptions extends Pick<BookOptions, "includeSources" | "profile" | "expandIncludes"> {
  /** Rename works on literal source; true is explicitly unsupported. */
  smartPunctuation?: false;
  /** Complete inventory of currently supplied image destination keys. Omission
   * means no supplied images. Keys are captured, trimmed and checked for
   * duplicates; image bytes are never requested. At most 4096 keys, 4096 UTF-8
   * bytes each, 16 MiB combined. Keep this inventory fixed until applying. */
  readonly imageDestinations?: readonly string[];
}
/** Plan one chapter/include move, preserving incoming/outgoing links, image
 * destinations and transclusion directives across the complete source graph.
 * The host explicitly applies the complete resulting source set. Canonical
 * relative paths, active include expansion and a matching WASM build are
 * required. Ambiguous or unprovable rewrites fail without partial results.
 * Inputs are owned before initialization; image/font bytes and presentation
 * remain unread. Supply the full imageDestinations inventory to preserve the
 * renderer's origin-qualified versus literal image-key binding. */
export function renameBookSource(
  files: readonly BookFile[],
  oldPath: string,
  newPath: string,
  options?: BookSourceRenameOptions,
): Promise<BookSourceRenameOutput>;
