import type { FmdAppearance, FmdAuthoringProfile, FmdPdfPage, FmdPdfRunning, FmdPdfTypography, FmdPdfVerificationReport } from "./franken_markdown.js";
export type FlowAuthoringProfile = FmdAuthoringProfile;
export type {
  FmdPdfPage as FlowPdfPage,
  FmdPdfRunning as FlowPdfRunning,
  FmdPdfRunningBand as FlowPdfRunningBand,
  FmdPdfRunningImage as FlowPdfRunningImage,
} from "./franken_markdown.js";

/** u64 wire values are lossless decimal strings. Number is never an identity. */
export type FlowIdentity = string | bigint;
export interface FlowToken {
  readonly revision: string;
  readonly layoutRevision: string;
}
export interface FlowTokenInput {
  readonly revision: FlowIdentity;
  readonly layoutRevision: FlowIdentity;
}
export interface FlowRect {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}
/** Enclosing original Markdown bytes, not an exact inline selection map. */
export interface FlowSourceSpan {
  readonly startByte: number;
  readonly endByte: number;
}
export interface FlowLayoutOptions {
  viewportWidth?: number;
  bodySize?: number;
  codeSize?: number;
  lineHeight?: number;
}
export interface FlowCreateOptions extends FlowLayoutOptions {
  font?: "sans" | "serif";
  /** Immutable Markdown dialect for preview, edits, assets and all publications.
   * Omit to preserve the existing extended dialect and legacy constructor. */
  profile?: FlowAuthoringProfile;
  /** Immutable source-aware typography for previews, edits, verification and exports. */
  smartPunctuation?: boolean;
}
/** One edit in original source UTF-16 coordinates; end is exclusive. */
export interface FlowBatchEdit {
  readonly start: number;
  readonly end: number;
  readonly replacement: string;
}
export interface FlowEditOptions {
  expectedRevision: FlowIdentity;
  /** Explicitly attest external bytes, base URI and authorization are unchanged. Defaults false. */
  reuseAssets?: boolean;
}
export interface FlowPageOptions {
  offset?: number;
  limit?: number;
  token?: FlowTokenInput;
}
export interface FlowSnapshotOptions extends FlowPageOptions {
  glyphs?: boolean;
}
/** Spatial cursor, not a snapshot offset. Reuse viewport/token until nextIndex is null. */
export interface FlowViewportOptions {
  viewport: FlowRect;
  afterIndex?: number;
  limit?: number;
  glyphs?: boolean;
  token?: FlowTokenInput;
}
export type FlowViewportItem = Exclude<FlowItem, FlowClipItem> & {
  readonly effectiveClip: FlowRect;
};
export interface FlowViewportPage extends FlowToken {
  readonly profile?: FlowAuthoringProfile;
  readonly smartPunctuation?: true;
  readonly schemaVersion: 1;
  readonly queryKind: "viewport-v1";
  readonly shapingProfile: "bundled-simple-ltr";
  readonly viewport: FlowRect;
  readonly totalBounds: FlowRect;
  readonly afterIndex: number;
  /** Complete inventory count, including clip commands omitted from items. */
  readonly total: number;
  /** Leaf entries inspected by this query, excluding initial index construction. */
  readonly visitedEntries: number;
  readonly nextIndex: number | null;
  /** Includes all text at visible Y to preserve shared line baselines. */
  readonly items: readonly FlowViewportItem[];
}
export interface FlowPage extends FlowToken {
  readonly profile?: FlowAuthoringProfile;
  readonly smartPunctuation?: true;
  readonly schemaVersion: 1;
  readonly offset: number;
  readonly total: number;
  readonly nextOffset: number | null;
}
export interface FlowGlyph {
  readonly glyphId: number;
  readonly clusterIndex: number;
  readonly fontId: string;
  readonly xAdvance: number;
  readonly yAdvance: number;
  readonly xOffset: number;
  readonly yOffset: number;
}
export interface FlowCluster {
  readonly index: number;
  readonly bytes: readonly [number, number];
  readonly utf16: readonly [number, number];
  readonly glyphs: readonly [number, number];
  readonly xStart: number;
  readonly xEnd: number;
  readonly fontId: string;
}
export interface FlowFontRun {
  readonly coordinateSpace: "fragment-utf8-and-utf16";
  readonly fontId: string;
  readonly fontSize: number;
  readonly direction: "ltr" | "rtl";
  readonly fontOrigin: "bundled" | "system";
  readonly script: string;
  readonly language: string;
  readonly totalAdvance: number;
  readonly clusterCount: number;
  readonly glyphCount: number;
  readonly clusters?: readonly FlowCluster[];
  readonly glyphs?: readonly FlowGlyph[];
}
export interface FlowItemBase {
  readonly index: number;
  readonly bounds: FlowRect;
  readonly enclosingSourceSpan: FlowSourceSpan;
}
export interface FlowTextItem extends FlowItemBase {
  readonly kind: "text";
  readonly text: string;
  readonly colorRole: string;
  readonly fontSize: number;
  readonly fontRun: FlowFontRun | null;
  /** Optional native RGBA label color in 0..1. Omission retains colorRole. */
  readonly fill?: readonly [number, number, number, number];
  /** Absolute logical baseline supplied by native mixed-line layout. Finite
   * within bounds; absent/null retains the legacy font-derived baseline. */
  readonly baselineY?: number | null;
  /** Source-preserving inline formula fallback; nonempty, at most 160 Unicode
   * scalar values. The text remains the exact source, not a fabricated glyph. */
  readonly mathFallback?: string;
}
export interface FlowImageItem extends FlowItemBase {
  readonly kind: "image";
  readonly requestId: string;
  readonly destination: string;
  readonly altText: string;
  readonly isResolved: boolean;
}
export interface FlowAnchorItem extends FlowItemBase {
  readonly kind: "anchor";
  readonly target: string;
  readonly isHeading: boolean;
  readonly level: number;
}
export interface FlowVectorItem extends FlowItemBase {
  readonly kind: "vector";
  readonly shape:
    | "horizontal-rule"
    | "table-border"
    | "callout-accent-bar"
    | "checkbox-outline"
    | "checkbox-check"
    | "diagram-box"
    | "diagram-arrow"
    | "diagram-connector";
  readonly strokeWidth: number;
  readonly colorRole: string;
}
/** Absolute logical display coordinates (y increases downward). Filled
 * contours must close; stroke-only paths may have nonempty open subpaths.
 * Bounds include endpoints, control points and the conservative stroke halo. */
export type FlowDisplayPathCommand =
  | readonly ["M", number, number]
  | readonly ["L", number, number]
  | readonly ["Q", number, number, number, number]
  | readonly ["C", number, number, number, number, number, number]
  | readonly ["Z"];
export interface FlowPathStroke {
  readonly color: readonly [number, number, number, number];
  /** Finite positive logical width, at most 1,000,000. */
  readonly width: number;
  /** At most 16 finite nonnegative lengths, each at most 1,000,000.
   * A nonempty pattern must contain at least one positive length. */
  readonly dash: readonly number[];
  readonly dashOffset: number;
  readonly cap: "butt" | "round" | "square";
  readonly join: "miter" | "round" | "bevel";
  /** Finite value from 1 through 1,000,000. */
  readonly miterLimit: number;
}
export interface FlowPathItem extends FlowItemBase {
  readonly kind: "path";
  readonly colorRole: string;
  /** Explicit RGBA in 0..1. With stroke, null means no fill; without stroke,
   * null preserves legacy filling with the semantic palette role. */
  readonly fill: readonly [number, number, number, number] | null;
  /** Absent/null retains legacy closed, filled path behavior. */
  readonly stroke?: FlowPathStroke | null;
  /** At most 65,536 commands per item, 262,144 across a native display. */
  readonly commands: readonly FlowDisplayPathCommand[];
}
export interface FlowClipItem extends FlowItemBase {
  readonly kind: "clip";
  readonly childCount: number;
}
export type FlowItem =
  | FlowTextItem
  | FlowImageItem
  | FlowAnchorItem
  | FlowVectorItem
  | FlowPathItem
  | FlowClipItem;
export interface FlowSnapshot extends FlowPage {
  readonly sourceLengthBytes: number;
  readonly sourceLengthUtf16: number;
  readonly pendingAssetCount: number;
  readonly readingNodeCount: number;
  readonly shapingProfile: "bundled-simple-ltr";
  readonly sourceMapping: "enclosing-block-bytes";
  readonly totalBounds: FlowRect;
  readonly options: Readonly<Required<FlowLayoutOptions>>;
  readonly items: readonly FlowItem[];
  readonly cache: {
    readonly hits: string;
    readonly misses: string;
    readonly evictions: string;
    readonly retainedEntries: number;
    readonly retainedPayloadBytes: number;
  };
}
/** Retained destination plus the core's conservative activation decision.
 * An activeTarget is not host authorization to navigate or fetch. */
export interface FlowReadingLink {
  readonly target: string;
  readonly activeTarget: string | null;
}
export interface FlowReadingInlineStyle {
  readonly bold: boolean;
  readonly italic: boolean;
  readonly code: boolean;
  readonly strikethrough: boolean;
}
/** Ordered, non-overlapping UTF-8 ranges in this node's unsplit reading text.
 * These are not source offsets or shaped Canvas fragment coordinates. */
export interface FlowReadingInlineRun {
  readonly startByte: number;
  readonly endByte: number;
  readonly style: FlowReadingInlineStyle;
  readonly link: FlowReadingLink | null;
  /** Exact TeX occupies this reading-text range. Absence/null means ordinary
   * text; display selects the math engine's display style within this leaf. */
  readonly math?: "inline" | "display" | null;
}
/** One parser-derived enclosing list item. IDs belong to this source snapshot,
 * not stable editor identities. The outermost ancestor comes first. */
export interface FlowReadingListItem {
  readonly listId: string;
  readonly ordered: boolean;
  /** Exact unsigned 64-bit decimal starting ordinal. */
  readonly start: string;
  readonly itemIndex: number;
  readonly task: boolean | null;
}
export interface FlowReadingNode {
  /** Ownership of a rendered GFM+ glossary term or description. Image-only parts
   * may produce several nodes with the same partIndex; listId is snapshot-local. */
  readonly definitionPart?: {
    readonly listId: string;
    readonly partIndex: number;
    readonly kind: "term" | "description";
  };
  /** Authored physical column count for a merged table cell. Absence means one column. */
  readonly columnSpan?: number;
  /** Resolved physical row count for a merged table cell. Absence means one row. */
  readonly rowSpan?: number;
  /** Engine-assigned heading/note destination, including collision suffixes.
   * Absent on other roles and legacy producers; never infer from reading text. */
  readonly anchorId?: string | null;
  /** Additional engine-allocated GitHub-style fragment for this same heading.
   * Absent when identical to or shadowed by a canonical destination. */
  readonly anchorAlias?: string | null;
  readonly role:
    | "document"
    | "heading"
    | "paragraph"
    | "code-block"
    | "math"
    | "diagram"
    | "list"
    | "list-item"
    | "table"
    | "table-header-row"
    | "table-row"
    | "table-header-cell"
    | "table-cell"
    | "blockquote"
    | "thematic-break"
    | "image";
  readonly level?: number;
  readonly text: string;
  readonly bounds: FlowRect;
  readonly enclosingSourceSpan: FlowSourceSpan;
  readonly children: readonly FlowReadingNode[];
  /** Optional for legacy schema-1 producers; emitted by current native flow. */
  readonly inlineRuns?: readonly FlowReadingInlineRun[];
  /** Enclosing link on a standalone image, including empty-alt images. */
  readonly imageLink?: FlowReadingLink | null;
  /** Root ownership for every block, not only item-leading paragraphs. Empty
   * means outside a list; absent means legacy unknown. Cells inherit the row. */
  readonly listPath?: readonly FlowReadingListItem[];
}
export interface FlowReadingPage extends FlowPage {
  readonly nodes: readonly FlowReadingNode[];
}
export interface FlowAssetRequest {
  readonly id: string;
  readonly generation: string;
  readonly kind: string;
  readonly url: string;
  readonly altText: string;
  readonly enclosingSourceByteOffset: number;
  readonly estimatedWidth: number;
  readonly estimatedHeight: number;
}
export interface FlowAssetPage extends FlowPage {
  readonly requests: readonly FlowAssetRequest[];
}
export interface FlowAssetResult {
  requestId: FlowIdentity;
  generation: FlowIdentity;
  width: number;
  height: number;
  /** Omit for a dimension-only result. Payloads are never fetched by the engine. */
  bytes?: Uint8Array;
}
export interface FlowHit extends FlowToken {
  readonly profile?: FlowAuthoringProfile;
  readonly smartPunctuation?: true;
  readonly schemaVersion: 1;
  readonly linkTarget: string | null;
  readonly hit: null | {
    readonly itemIndex: number;
    readonly enclosingSourceSpan: FlowSourceSpan;
    /** Present for shaped text, absent for an image hit. */
    readonly coordinateSpace?: "fragment-utf16";
    readonly byteOffset?: number;
    readonly utf16Offset?: number;
    readonly clusterIndex?: number;
    readonly isExact?: boolean;
    readonly visualX?: number;
    readonly affinity?: "leading" | "trailing";
  };
}
export interface FlowSelection extends FlowToken {
  readonly profile?: FlowAuthoringProfile;
  readonly smartPunctuation?: true;
  readonly schemaVersion: 1;
  readonly itemIndex: number;
  readonly coordinateSpace: "fragment-utf16";
  readonly text: string;
  readonly enclosingSourceSpan: FlowSourceSpan;
  readonly rectangles: readonly FlowRect[];
}
/** Editing is synchronous after creation; document export returns a Promise.
 * Run in a Worker for off-main-thread editing and export. Edits still reparse
 * complete bounded snapshots; this is not incremental parsing.
 */
export interface FlowSession {
  readonly disposed: boolean;
  /** Immutable, acknowledged authoring dialect; undefined retains legacy behavior. */
  readonly profile: FlowAuthoringProfile | undefined;
  readonly smartPunctuation: boolean;
  /** False with older native binaries; snapshot remains usable. */
  readonly supportsViewport: boolean;
  /** False for older native packages; batching never falls back to partial writes. */
  readonly supportsAssetBatches: boolean;
  /** False for legacy native packages; atomic edits never fall back to partial writes. */
  readonly supportsEditBatches: boolean;
  /** False for legacy native packages; explicit mode changes require this capability. */
  readonly supportsCodeHighlighting: boolean;
  /** Last successful native mode. Defaults false; retained across edits and reflows. */
  readonly codeHighlighting: boolean;
  readonly revision: string;
  readonly layoutRevision: string;
  readonly token: FlowToken;
  readonly source: string;
  readonly layoutOptions: Required<FlowLayoutOptions>;
  /** Offsets refer to the original source in UTF-16 units, as textarea uses. */
  edit(
    startUtf16: number,
    endUtf16: number,
    replacement: string,
    options: FlowEditOptions,
  ): FlowToken;
  editBytes(
    startByte: number,
    endByte: number,
    replacement: string,
    options: FlowEditOptions,
  ): FlowToken;
  /** Up to 4,096 unordered, non-overlapping edits against one source revision.
   * Same-position insertions retain caller order. A changed batch publishes one
   * source/layout revision; empty/identity input publishes none. Combined UTF-8
   * replacement bytes and final source are bounded to 4 MiB. Requires
   * supportsEditBatches; a failed batch leaves the prior snapshot intact. */
  editMany(edits: readonly FlowBatchEdit[], options: FlowEditOptions): FlowToken;
  replaceSource(source: string, options: FlowEditOptions): FlowToken;
  /** Atomic syntax paint change. Changed mode advances only layoutRevision;
   * equal mode is a no-op. Source/assets survive, and old item indices are stale.
   * Both identities are required, including for a no-op. No silent fallback. */
  setCodeHighlighting(enabled: boolean, token: FlowTokenInput): FlowToken;
  reflow(options: FlowLayoutOptions, token: FlowTokenInput): FlowToken;
  provideAsset(result: FlowAssetResult): FlowToken;
  /** One atomic parse/reflow and layout revision for up to 1,024 pending images.
   * At most 8 MiB per payload and 32 MiB combined, including retained assets.
   * Empty input is a no-op; any rejected result consumes no requests.
   * Caller buffers are copied, never detached. Requires supportsAssetBatches. */
  provideAssets(results: readonly FlowAssetResult[]): FlowToken;
  reloadAssets(expectedRevision: FlowIdentity): FlowToken;
  snapshot(options?: FlowSnapshotOptions): FlowSnapshot;
  viewport(options: FlowViewportOptions): FlowViewportPage;
  readingOrder(options?: FlowPageOptions): FlowReadingPage;
  pendingAssets(options?: FlowPageOptions): FlowAssetPage;
  /** Captures a token when called; editing between pages makes iteration throw. */
  pages(options?: Omit<FlowSnapshotOptions, "offset">): IterableIterator<FlowSnapshot>;
  hitTest(x: number, y: number, token: FlowTokenInput): FlowHit;
  /** Selects fragment-local reading text, not original Markdown offsets. */
  selectText(
    itemIndex: number,
    startUtf16: number,
    endUtf16: number,
    token: FlowTokenInput,
  ): FlowSelection;
  copySource(startByte: number, endByte: number, expectedRevision: FlowIdentity): string;
  fontBytes(fontId: FlowIdentity): Uint8Array;
  /** Exact immutable-font paths. At most 256 glyph IDs; empty requests return metrics only. */
  glyphOutlines(fontId: FlowIdentity, glyphIds: readonly number[] | Uint16Array): FlowGlyphOutlines;
  assetBytes(requestId: FlowIdentity, expectedRevision: FlowIdentity): Uint8Array | null;
  /** Shared document renderer, not Canvas capture. Requires encoded bytes for
   * every source image, including images absent from visible display items.
   * A matching native asset-inventory binding is required; older artifacts can
   * still edit but reject exports with UNSUPPORTED_WASM_PACKAGE.
   * Rejects if source/assets change while the export is awaited. */
  exportDocument<F extends FlowExportFormat>(
    format: F,
    options: FlowExportOptionsByFormat[F] | undefined,
    token: FlowTokenInput,
  ): Promise<FlowExportResult>;
  /** One revision-fenced publication transaction. All requests are admitted
   * before work, retained source/assets are captured once, and no result array
   * is returned unless every requested renderer succeeds. Formats are unique. */
  exportDocuments(
    requests: readonly FlowExportRequest[],
    token: FlowTokenInput,
  ): Promise<readonly FlowExportResult[]>;
  /** Adapter support; a matching verifyPdfConfigured WASM export is also required. */
  readonly supportsPdfVerification: boolean;
  /** Full native PDF layout report for the captured source, grammar and
   * complete authorized image inventory used by PDF export. Rejects stale
   * source/layout tokens and shares the physical export slot. Emits no PDF. */
  verifyPdf(
    options: FlowPdfVerificationOptions | undefined,
    token: FlowTokenInput,
  ): Promise<FlowPdfVerificationResult>;
  /** Idempotent; releases Rust-owned source, display and font-run cache. */
  dispose(): void;
}
export class FlowError extends Error {
  readonly code: string;
  constructor(code: string, message: string, options?: ErrorOptions);
}
export function init(
  input?: string | URL | Request | Response | BufferSource | WebAssembly.Module,
): Promise<void>;
/** Shares the package's initialized WASM instance. Enforces 4 MiB UTF-8 source
 * admission before WASM ingress; rejects unpaired JS surrogates instead of
 * silently replacing source text. No network/image loading is performed.
 */
export function createFlowSession(
  markdown: string,
  options?: FlowCreateOptions,
): Promise<FlowSession>;

/** Baseline-relative y-up font design units, filled with nonzero winding.
 * Providers may retain exact quadratic or cubic curves from their source face. */
export type FlowPathCommand =
  | readonly ["M", number, number]
  | readonly ["L", number, number]
  | readonly ["Q", number, number, number, number]
  | readonly ["C", number, number, number, number, number, number]
  | readonly ["Z"];
export interface FlowGlyphOutline {
  readonly glyphId: number;
  readonly commands: readonly FlowPathCommand[];
}
export interface FlowGlyphOutlines {
  readonly schemaVersion: 1;
  readonly fontId: string;
  readonly unitsPerEm: number;
  readonly ascent: number;
  readonly descent: number;
  readonly lineGap: number;
  readonly glyphs: readonly FlowGlyphOutline[];
}

export type FlowExportFormat = "html" | "pdf" | "epub" | "svg";
export interface FlowExportOptions {
  /** Native export palette, captured before enqueue; does not recolor the preview. */
  appearance?: FmdAppearance;
  title?: string;
  lang?: string;
  toc?: boolean;
  tocDepth?: number;
  /** Published bytes only, not a WASM-heap ceiling. Default/max 64 MiB. */
  maxOutputBytes?: number;
}
export interface FlowHtmlExportOptions extends FlowExportOptions {
  /** Verbatim author metadata, at most 64 KiB UTF-8. Omitted values inherit
   * source frontmatter; an explicit empty string suppresses inheritance.
   * Requires a matching renderHtmlConfiguredMetadata binding when nonempty. */
  author?: string;
  /** Retain complete OpenType fonts for browser shaping; default subset. */
  fontEmbedding?: "subset" | "full";
  darkMode?: "auto" | "disabled";
  /** Native embedded font container; omitted keeps the WOFF1 default. */
  htmlFontFormat?: "woff1" | "woff2" | "ttf";
  /** Replacement stylesheet, at most 4 MiB UTF-8. Empty explicitly disables defaults. */
  customCss?: string;
}
/** Reflowable native EPUB output, not a capture of editor geometry. */
export interface FlowEpubExportOptions extends FlowExportOptions {
  /** Verbatim creator metadata, at most 64 KiB UTF-8. Omitted or empty values
   * allow source-frontmatter inheritance, as in renderEpub. Requires matching bindings. */
  author?: string;
  /** Retain complete supplied/bundled fonts for reader shaping; default subset. */
  fontEmbedding?: "subset" | "full";
  darkMode?: "auto" | "disabled";
  /** Verbatim EPUB stylesheet, at most 4 MiB UTF-8. Empty explicitly disables defaults. */
  customCss?: string;
}
/** Native single-page SVG, not a Canvas screenshot. Auto retains deterministic light. */
export interface FlowSvgExportOptions {
  appearance?: FmdAppearance;
  /** Poster width in points: 144..14400, default 612. */
  maxWidthPt?: number;
  /** Insert a native linked body outline; explicit Markdown markers own placement. */
  toc?: boolean;
  /** Greatest source heading level to include (1..6). */
  tocDepth?: number;
  /** Published bytes only, not a WASM-heap ceiling. Default/max 64 MiB. */
  maxOutputBytes?: number;
}
export interface FlowPdfExportOptions extends FlowExportOptions {
  /** Native single-document archival emission. Omitted/off preserves ordinary
   * PDF; requires matching bindings and does not certify PDF/A conformance. */
  pdfA?: "off" | "2b";
  /** Native archival policy; true requires pdfA: "2b". No ordinary fallback. */
  pdfAStrict?: boolean;
  /** Opt-in body baseline spacing: 1..144 pt, rounded to 0.001 pt; 0 disables.
   * Incompatible with fitToPages. Captured before enqueue. */
  baselineGridPt?: number;
  /** Shared native paper contract. Copied before enqueue; units are points. */
  page?: FmdPdfPage;
  /** At most 4096 UTF-8 bytes per slot and 16384 UTF-16 units combined. Unknown
   * tokens stay literal. skipFirstPage=true requires nonempty text, a rule or an image. */
  running?: FmdPdfRunning;
  /** Explicit export-only images, including logos absent from Markdown. Exact
   * Uint8Array views are copied before enqueue. At most 8 MiB each / 32 MiB
   * total; combined session/explicit image limits and conflict checks apply. */
  pdfImages?: readonly { destination: string; bytes: Uint8Array }[];
  author?: string;
  /** Deterministic default 0; nonnegative safe integer seconds. */
  metadataEpochSeconds?: number;
  pageNumbers?: boolean;
  codeLineNumbers?: boolean;
  baseFontSize?: number;
  headingScale?: number;
  tableFontSize?: number;
  fitToPages?: number;
  microtype?: "disabled" | "protrusion" | "expansion";
  /** Native line breaking and spacing, captured before queueing. */
  typography?: FmdPdfTypography;
  /** Opt into native global page breaking; omitted/false keeps the default. */
  optimalPagination?: boolean;
  /** Require exact final PDF page breaking; implies optimalPagination.
   * Default false. Native refusals preserve their PAGINATION_* error code. */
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
}
/** PDF publication settings without archival emission. Session font/profile
 * remain immutable; no ambient resource loading or export-time grammar change. */
export interface FlowPdfVerificationOptions extends Omit<FlowPdfExportOptions,
  "pdfA" | "pdfAStrict" | "maxOutputBytes"> {
  /** Complete report as UTF-8 JSON; default/max 8 MiB. Not a WASM-heap limit. */
  maxOutputBytes?: number;
}
export interface FlowPdfVerificationResult extends FlowToken {
  readonly schemaVersion: 1;
  readonly format: "pdf-verification";
  readonly profile?: FlowAuthoringProfile;
  readonly smartPunctuation?: true;
  readonly appearance?: FmdAppearance;
  readonly font: "sans" | "serif";
  readonly sourceLengthBytes: number;
  readonly assetCount: number;
  readonly assetBytes: number;
  /** Owned full native report; its canonical digest is retained unchanged. */
  readonly report: FmdPdfVerificationReport;
}
export interface FlowExportOptionsByFormat {
  html: FlowHtmlExportOptions;
  pdf: FlowPdfExportOptions;
  epub: FlowEpubExportOptions;
  svg: FlowSvgExportOptions;
}
export type FlowExportRequest = {
  [F in FlowExportFormat]: {
    readonly format: F;
    readonly options?: FlowExportOptionsByFormat[F];
  };
}[FlowExportFormat];
export interface FlowExportDiagnostic {
  readonly severity: "warning" | "error";
  /** Original source UTF-8 byte offsets, not Canvas fragment coordinates. */
  readonly start: number;
  readonly end: number;
  readonly message: string;
  /** Stable native renderer reason code, when supplied. */
  readonly code?: string;
  /** Document-level findings use start=end=0 rather than guessed source spans. */
  readonly scope?: "document";
}
export interface FlowExportResult extends FlowToken {
  /** The session dialect used by the document renderer, when explicitly selected. */
  readonly profile?: FlowAuthoringProfile;
  readonly smartPunctuation?: true;
  /** Explicit palette acknowledged by the native exporter for this request. */
  readonly appearance?: FmdAppearance;
  readonly schemaVersion: 1;
  readonly format: FlowExportFormat;
  readonly mimeType: "text/html; charset=utf-8" | "application/pdf" | "application/epub+zip" | "image/svg+xml";
  readonly font: "sans" | "serif";
  readonly sourceLengthBytes: number;
  readonly assetCount: number;
  readonly assetBytes: number;
  /** Owned output. No host, WASM, or worker buffer is detached from its owner. */
  readonly bytes: Uint8Array;
  readonly diagnostics: readonly FlowExportDiagnostic[];
  /** Present only for successfully emitted archival PDF output. */
  readonly pdfA?: "2b";
  readonly pdfAStrict?: boolean;
}
