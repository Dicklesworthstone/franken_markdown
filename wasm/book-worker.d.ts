import type { BookChapterPreviewOutput, BookFile, BookLinkReport, BookLinksOutput, BookOptions, BookOutput, BookPdfVerificationOutput, BookPdfVerificationReport, BookSourceDiagnosticsOutput, BookSourceRenameOptions, BookSourceRenameOutput, BookSearchIndex, BookSearchIndexOutput } from "./book.js";
export type BookFormat = "pdf" | "epub" | "site";
export type BookWorkerFormat = BookFormat | "preview" | "chapter-preview" | "inspection" | "links" | "diagnostics" | "search-index" | "pdf-verification";
/** A transport capture revision is local to this worker client, not a native
 * source revision. Present only when the worker negotiated source deltas. */
export interface BookWorkerCapture {
  readonly retainedInputRevision?: number;
}
export interface BookPreviewOutput extends BookWorkerCapture {
  readonly smartPunctuation?: true;
  /** Explicit appearance preset acknowledged by the retained native renderer. */
  readonly appearance?: BookOptions["appearance"];
  /** Explicit authoring dialect acknowledged by the retained native renderer. */
  readonly profile?: BookOptions["profile"];
  /** Successful complete-font preview receipt; omitted for subsets. */
  readonly fontEmbedding?: "full";
  readonly format: "book-preview";
  readonly mimeType: "application/json";
  readonly extension: "json";
  readonly sourceLength: number;
  /** UTF-8 fmd-book-preview-v1 JSON; generated HTML is untrusted host input. */
  readonly bytes: Uint8Array;
  blob(): Blob;
}
/** selectedChapter belongs to this operation, not retained BookOptions. */
export interface BookChapterPreviewRequest {
  signal?: AbortSignal;
  /** Zero-based integer in the captured chapter order; default 0. */
  selectedChapter?: number;
}
export interface BookChapterWorkerOutput extends Omit<BookChapterPreviewOutput, "filename">, BookWorkerCapture {
  readonly selectedChapter: number;
  /** Only an old native package takes the bounded whole-site ZIP fallback.
   * Native render/limit/protocol failures never trigger that larger operation. */
  readonly previewMode: "native-chapter" | "site-fallback";
}
/** Navigation report from an explicitly revision-fenced retained source operation. */
export interface BookRetainedLinksOutput extends Omit<BookLinksOutput, "filename">, BookWorkerCapture {}
/** Complete assembled-publication verification, bound to the requested chapter
 * order and captured source size. PDF/A settings describe emission policy,
 * never independent conformance certification. */
export interface BookPdfVerificationWorkerOutput extends Omit<BookPdfVerificationOutput, "filename">, BookWorkerCapture {}
export interface BookSearchIndexWorkerOutput extends Omit<BookSearchIndexOutput, "filename"> {
  /** Parsed once at the receiving boundary; immutable and checked against the
   * requested chapter order and exact source-byte count. */
  readonly index: BookSearchIndex;
}
export interface BookInspectionOutput {
  readonly format: "book-inspection";
  /** Verified source dialect; absent when the legacy default was requested. */
  readonly profile?: BookOptions["profile"];
  readonly mimeType: "application/json";
  readonly extension: "json";
  readonly sourceLength: number;
  /** UTF-8 fmd-book-inspection-v1 JSON for original source chapters.
   * Failed checks are explicit; this is not publication conformance. */
  readonly bytes: Uint8Array;
  blob(): Blob;
}
export interface BookWorker {
  readonly busy: boolean;
  /** Prepare a complete native source-only rename in one disposable worker.
   * Cancellation/timeout terminates work; source is only changed when the host
   * explicitly installs the returned report. No publication or asset load is
   * started. Requires matching worker scripts and the renameBookSource ABI. */
  renameSource(
    files: readonly BookFile[],
    oldPath: string,
    newPath: string,
    options?: BookSourceRenameOptions,
    request?: { signal?: AbortSignal },
  ): Promise<BookSourceRenameOutput>;
  /** Extract an explicitly selected TTC/OTC face in an isolated worker.
   * Owns the exact input view before yielding; never transfers caller buffers.
   * Collection and selected-face payloads are capped at 32 MiB, further bounded
   * by this client's maxOutputBytes. The face is standalone SFNT and can be
   * supplied to any existing font slot. No book/source/asset authority is read.
   * Cancellation/timeout physically terminates extraction; an older package
   * rejects with UNSUPPORTED_WASM_PACKAGE. This operation releases idle books. */
  extractFontCollectionFace(
    bytes: ArrayBuffer | ArrayBufferView,
    faceIndex?: number,
    request?: { signal?: AbortSignal },
  ): Promise<{ readonly bytes: Uint8Array; readonly faceIndex: number; readonly faceCount: number }>;
  /** True for the selected-chapter worker protocol. Not a native ABI claim;
   * older custom worker adapters may omit this capability marker. */
  readonly supportsChapterPreview?: boolean;
  /** Full source-collection replacement protocol, not a native ABI claim. */
  readonly supportsSourceSet?: boolean;
  /** Whether an idle book last used for preview is currently retained. */
  readonly hasRetainedPreview: boolean;
  /** Whether any idle native book is retained, including preview-only mode. */
  readonly hasRetainedBook: boolean;
  /** Current idle transport capture, or null while busy/released/unsupported.
   * Every successful retained export advances it, even with unchanged source. */
  readonly retainedInputRevision: number | null;
  /** A single export owns a worker. Concurrent calls reject with BOOK_BUSY.
   * Assets are snapshotted, never transferred out of caller-owned buffers. */
  render(
    files: readonly BookFile[],
    format: BookFormat,
    options?: BookOptions,
    request?: { signal?: AbortSignal },
  ): Promise<Omit<BookOutput, "filename"> & BookWorkerCapture>;
  /** Bounded chapter HTML derived from the Rust site export. Not PDF pages. */
  render(
    files: readonly BookFile[],
    format: "preview",
    options?: BookOptions,
    request?: { signal?: AbortSignal },
  ): Promise<BookPreviewOutput>;
  /** One chapter HTML plus the full navigation map; requires matching worker
   * scripts. Supports 4096 chapters on a capable native package, 8 MiB selected
   * HTML and 64 MiB wire JSON. Old native packages retain the legacy ZIP limits.
   * Both modes preserve untrusted HTML and require an isolated reader. */
  render(
    files: readonly BookFile[],
    format: "chapter-preview",
    options?: BookOptions,
    request?: BookChapterPreviewRequest,
  ): Promise<BookChapterWorkerOutput>;
  /** Source-only structural/accessibility inspection under the captured profile.
   * Other publication options, images, fonts and include sources are ignored
   * and are not transferred to the worker. Explicit profiles require matching
   * native analysis and worker receipts; they never silently use a default.
   * Original-source inspection explicitly rejects smartPunctuation: true. */
  render(
    files: readonly BookFile[],
    format: "inspection",
    options?: BookOptions,
    request?: { signal?: AbortSignal },
  ): Promise<BookInspectionOutput>;
  /** Expanded local HTML navigation checks. Authoring profile, punctuation and include policy
   * are captured; images, fonts and presentation settings are never transferred. */
  render(
    files: readonly BookFile[],
    format: "links",
    options?: BookOptions,
    request?: { signal?: AbortSignal },
  ): Promise<Omit<BookLinksOutput, "filename">>;
  /** Reader-visible full-book index from expanded ASTs. Source-only and one-shot;
   * no image/font transfer or whole-site render. Cancellation terminates native
   * work, and late/foreign chapter replies cannot replace the captured index. */
  render(
    files: readonly BookFile[],
    format: "search-index",
    options?: BookOptions,
    request?: { signal?: AbortSignal },
  ): Promise<BookSearchIndexWorkerOutput>;
  /** Parser diagnostics use the captured authoring profile, punctuation and include policy.
   * No image/font/presentation authority is read or transferred. One-shot only. */
  render(
    files: readonly BookFile[],
    format: "diagnostics",
    options?: BookOptions,
    request?: { signal?: AbortSignal },
  ): Promise<Omit<BookSourceDiagnosticsOutput, "filename">>;
  /** Verify actual assembled PDF layout/navigation with the same captured
   * typography, page, includes, images and fonts as publication. Complete JSON
   * is capped at min(maxOutputBytes, 8 MiB); missing native support, malformed
   * or mismatched reports and strict pagination failures never fall back to
   * source-only checks. Cancellation/timeout terminates the owned worker. */
  render(
    files: readonly BookFile[],
    format: "pdf-verification",
    options?: BookOptions,
    request?: { signal?: AbortSignal },
  ): Promise<BookPdfVerificationWorkerOutput>;
  render(
    files: readonly BookFile[],
    format: BookWorkerFormat,
    options?: BookOptions,
    request?: BookChapterPreviewRequest,
  ): Promise<
    | (Omit<BookOutput, "filename"> & BookWorkerCapture)
    | BookPreviewOutput
    | BookChapterWorkerOutput
    | BookInspectionOutput
    | Omit<BookLinksOutput, "filename">
    | Omit<BookSourceDiagnosticsOutput, "filename">
    | BookPdfVerificationWorkerOutput
  >;
  /** Export after selective text changes to exact retained chapter/include keys.
   * Sends only changes; no settings, unchanged sources, image or font bytes.
   * [] re-exports unchanged source. "links" calls native validation without
   * rerendering or reparsing; its response is capped at 4 MiB.
   * "pdf-verification" runs the assembled publication verifier under the
   * retained settings/resources, with a separate 8 MiB report ceiling.
   * Paths/order/roles/resources cannot change.
   * Requires a negotiated idle retainedInputRevision. Stale local revisions
   * fail without discarding the newer capture. After expiry/worker failure,
   * supply a complete current snapshot with render(); no implicit retry occurs.
   * Native update/export/receipt failures retire the worker. Cancellation and
   * timeout still terminate synchronous rendering. Output is always complete. */
  renderSourceUpdate(
    changes: readonly BookFile[],
    format: "pdf-verification",
    options: { expectedRevision: number },
    request?: { signal?: AbortSignal },
  ): Promise<BookPdfVerificationWorkerOutput>;
  renderSourceUpdate(
    changes: readonly BookFile[],
    format: BookFormat | "preview" | "chapter-preview" | "links" | "pdf-verification",
    options: { expectedRevision: number },
    request?: BookChapterPreviewRequest,
  ): Promise<(Omit<BookOutput, "filename"> & BookWorkerCapture) | BookPreviewOutput | BookChapterWorkerOutput | BookRetainedLinksOutput | BookPdfVerificationWorkerOutput>;
  /** Capture complete current chapter/include text, then send only changed
   * strings against the idle source baseline. No images/fonts/settings are
   * read or transferred. Membership/order/roles must remain identical; use
   * renderSourceSet() for structural changes or render() for configuration changes. The source baseline
   * shares the idle worker lifetime and is released on expiry/cancellation. */
  renderSources(
    files: readonly BookFile[],
    format: "pdf-verification",
    options: { expectedRevision: number; includeSources?: readonly BookFile[] },
    request?: { signal?: AbortSignal },
  ): Promise<BookPdfVerificationWorkerOutput>;
  renderSources(
    files: readonly BookFile[],
    format: BookFormat | "preview" | "chapter-preview" | "links" | "pdf-verification",
    options: { expectedRevision: number; includeSources?: readonly BookFile[] },
    request?: BookChapterPreviewRequest,
  ): Promise<(Omit<BookOutput, "filename"> & BookWorkerCapture) | BookPreviewOutput | BookChapterWorkerOutput | BookRetainedLinksOutput | BookPdfVerificationWorkerOutput>;
  /** Replace the COMPLETE chapter/include collection against an idle capture.
   * Supports additions, removals, reordering and chapter/include role changes.
   * includeSources defaults to [] and revokes every previous include resource.
   * Source keys must be unique across both roles. Retained settings, fonts and
   * images cannot be changed here and their bytes are never retransferred.
   * A matching worker must explicitly acknowledge replacement. Native capability
   * gaps may reconstruct from the new capture; other failures never fall back.
   * After success, renderSources/renderSourceUpdate use the new source baseline.
   * selectedChapter addresses the NEW chapter order. Revision, cancellation,
   * expiry and failure handling match renderSourceUpdate(). */
  renderSourceSet(
    files: readonly BookFile[],
    format: "pdf-verification",
    options: { expectedRevision: number; includeSources?: readonly BookFile[] },
    request?: { signal?: AbortSignal },
  ): Promise<BookPdfVerificationWorkerOutput>;
  renderSourceSet(
    files: readonly BookFile[],
    format: BookFormat | "preview" | "chapter-preview" | "links" | "pdf-verification",
    options: { expectedRevision: number; includeSources?: readonly BookFile[] },
    request?: BookChapterPreviewRequest,
  ): Promise<(Omit<BookOutput, "filename"> & BookWorkerCapture) | BookPreviewOutput | BookChapterWorkerOutput | BookRetainedLinksOutput | BookPdfVerificationWorkerOutput>;
  /** Terminates running AND retained idle workers. The client can render again. */
  cancel(): void;
  /** Cancel in-flight work, but keep an already-idle book. Hosts must use
   * cancel() for resource revocation, suspension and explicit clearing. */
  cancelPending(): void;
  /** Idempotent; also cancels the current export. */
  dispose(): void;
}
export function createBookWorker(options?: {
  workerFactory?: () => Worker;
  /** Includes startup. Default 120000; allowed 1..600000 milliseconds. */
  timeoutMs?: number;
  /** Default and ceiling 128 MiB. Checked again before publishing to the host. */
  maxOutputBytes?: number;
  /** Opt in to one retained native book for both preview formats only. Default false.
   * Source edits use native transactions; settings/assets changes reconstruct.
   * render() sends a full snapshot; renderSourceUpdate() sends only changes. */
  retainPreview?: boolean;
  /** Opt in to one native session across PDF, EPUB, site, preview and assembled
   * PDF verification outputs.
   * Takes precedence over retainPreview. Text edits use updateSources; source
   * membership/order changes use replaceSources. Old edit APIs reconstruct from
   * the current snapshot. Settings or assets changes also reconstruct.
   * Full render() inspection/links remain source-only and release idle state.
   * Source-delta/set "links" checks reuse the retained native publication.
   * Failures/cancellation retire the session; no queue or persistence is added.
   * A matching worker script is required; unsupported responses fail explicitly.
   */
  retainBook?: boolean;
  /** Release idle retained books after this delay. Default 30000; 1..600000 ms. */
  idleTimeoutMs?: number;
}): BookWorker;

/** One captured edition, returned only after every selected export succeeds.
 * Outputs are separate native files, not a new wrapper archive. Containers are
 * frozen; byte views are caller-owned and may be modified after receipt. */
export interface BookPublicationOutput {
  readonly format: "book-publication";
  readonly sourceLength: number;
  /** Sum of the returned output view lengths, not a renderer heap estimate. */
  readonly byteLength: number;
  readonly outputs: ReadonlyArray<Omit<BookOutput, "filename">>;
  /** Present only after strict verification of this exact captured source.
   * Scope is local expanded HTML navigation, not output-format conformance. */
  readonly linkReport?: BookLinkReport;
  /** Complete clean assembled-PDF report, present after strictPdf verification. */
  readonly pdfReport?: BookPdfVerificationReport;
}
/** Read-only phase metadata; never partial files, sources, assets or save authority.
 * Counts describe the current attempt. A restart discards earlier private outputs. */
export interface BookPublicationProgress {
  readonly phase: "checking-links" | "rendering" | "verifying-publication" | "verifying-pdf" | "retrying";
  /** One-based attempt. A retrying event identifies the upcoming attempt. */
  readonly attempt: number;
  readonly maxAttempts: number;
  readonly completedFormats: number;
  readonly totalFormats: number;
  /** Present during rendering only. */
  readonly format?: BookFormat;
  /** Present during retrying only; other failures are never retried. */
  readonly retryCode?: "WORKER_FAILED" | "BOOK_CAPTURE_EXPIRED";
}
export interface BookPublicationRequest {
  signal?: AbortSignal;
  /** Verify internal navigation before creating a renderer. Default false.
   * Missing capability, invalid/incomplete reports and findings refuse output;
   * no unchecked fallback. Canonical chapter paths are required by the decoder.
   * BOOK_LINKS_FAILED carries a deeply frozen BookLinkReport as linkReport. */
  strictLinks?: boolean;
  /** Require a clean assembled PDF before releasing any files. Requires a PDF
   * output. BOOK_PDF_FINDINGS carries the full findings report as pdfReport. */
  strictPdf?: boolean;
  /** Observers may cancel the publisher; exceptions/rejections are ignored.
   * No progress notification makes an output downloadable or verified. */
  onProgress?: (progress: BookPublicationProgress) => void | Promise<void>;
}
export interface BookPublicationWorker {
  /** Covers the whole edition, not just the currently executing format. */
  readonly busy: boolean;
  /** Capture sources, settings, images and fonts before asynchronous startup.
   * Formats default to ["pdf", "epub", "site"]; supply 1..3 unique formats.
   * Later formats reuse the exact acknowledged capture through source deltas.
   * No partial output on errors, cancellation, timeout or aggregate overflow.
   * A fresh private worker is disposed after each edition, including success.
   * Rebuild older workers without retained source-capture support; no fallback
   * to independently captured per-format publications occurs. Recoverable worker
   * loss restarts the WHOLE edition from its original capture, not newer input.
   * Both strict verification gates rerun; outputs from attempts never mix. */
  render(
    files: readonly BookFile[],
    formats?: readonly BookFormat[],
    options?: BookOptions,
    request?: BookPublicationRequest,
  ): Promise<BookPublicationOutput>;
  /** Cancel the complete edition; the publisher remains reusable. */
  cancel(): void;
  /** Idempotent and permanent; terminates any active private worker. */
  dispose(): void;
}
export function createBookPublicationWorker(options?: {
  workerFactory?: () => Worker;
  /** Shared deadline across capture, optional verification and ALL formats. Default 120000;
   * allowed 1..600000 ms. Includes recovery/backoff; retries do not reset it.
   * Expiration terminates the private worker and never triggers a retry. */
  timeoutMs?: number;
  /** Combined output ceiling, default/maximum 128 MiB; not a heap bound. */
  maxOutputBytes?: number;
  /** Restart after WORKER_FAILED or BOOK_CAPTURE_EXPIRED. Default 1; integer
   * 0..2. Zero disables recovery. Fresh workers use the same owned capture;
   * prior private outputs are discarded. Backoff is 100 ms, then 200 ms.
   * Cancellation, native/protocol/verification faults and limits never retry. */
  maxWorkerRetries?: number;
}): BookPublicationWorker;
