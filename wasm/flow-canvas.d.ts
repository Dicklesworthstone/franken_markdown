import type {
  FlowGlyphOutlines,
  FlowGlyph,
  FlowCluster,
  FlowFontRun,
  FlowHit,
  FlowIdentity,
  FlowLayoutOptions,
  FlowRect,
  FlowItem,
  FlowTextItem,
  FlowClipItem,
  FlowSnapshot,
  FlowSnapshotOptions,
  FlowToken,
  FlowTokenInput,
  FlowViewportOptions,
  FlowViewportPage,
} from "./flow.js";

/** An explicit provider contract; native bundled Flow remains simple LTR. */
export const HOST_POSITIONED_HORIZONTAL_PROFILE: "host-positioned-horizontal-v1";
export type FlowCanvasShapingProfile = "bundled-simple-ltr" | typeof HOST_POSITIONED_HORIZONTAL_PROFILE;
/** Glyphs retain visual paint order; clusters retain logical source order.
 * Source ranges must cover item.text exactly in both UTF-8 and UTF-16, with
 * horizontal nonnegative advances. System origins describe a captured face:
 * the provider supplies its exact immutable glyph outlines, never a font name. */
export interface HostPositionedCanvasFontRun extends FlowFontRun {
  readonly clusters: readonly FlowCluster[];
  readonly glyphs: readonly FlowGlyph[];
}
export interface HostPositionedCanvasTextItem extends FlowTextItem {
  readonly fontRun: HostPositionedCanvasFontRun;
  /** Absolute baseline in logical document coordinates, inside bounds. */
  readonly baselineY: number;
}
export type HostPositionedCanvasItem = Exclude<FlowItem, FlowTextItem> | HostPositionedCanvasTextItem;
export interface HostPositionedCanvasSnapshot extends Omit<FlowSnapshot, "shapingProfile" | "items"> {
  readonly shapingProfile: typeof HOST_POSITIONED_HORIZONTAL_PROFILE;
  readonly items: readonly HostPositionedCanvasItem[];
}
export interface HostPositionedCanvasViewportPage extends Omit<FlowViewportPage, "shapingProfile" | "items"> {
  readonly shapingProfile: typeof HOST_POSITIONED_HORIZONTAL_PROFILE;
  readonly items: readonly (Exclude<HostPositionedCanvasItem, FlowClipItem> & {
    readonly effectiveClip: FlowRect;
  })[];
}
export type FlowCanvasSnapshot = FlowSnapshot | HostPositionedCanvasSnapshot;
export type FlowCanvasViewportPage = FlowViewportPage | HostPositionedCanvasViewportPage;

/** Structural subset satisfied by native synchronous/worker Flow sessions and
 * explicit host-positioned providers. All pages in one paint must declare the
 * same shaping profile. Providers own layout, source provenance and hit testing;
 * Canvas never reshapes, reorders or discovers fonts. Host font IDs are immutable
 * within this provider object, and its outline cache is isolated from others. */
export interface CanvasFlowSession {
  readonly disposed: boolean;
  readonly token: FlowToken;
  readonly layoutOptions: Required<FlowLayoutOptions>;
  /** Only true enables indexed reads; missing/false preserves legacy snapshots. */
  readonly supportsViewport?: boolean;
  viewport?(options: FlowViewportOptions): FlowCanvasViewportPage | Promise<FlowCanvasViewportPage>;
  snapshot(options?: FlowSnapshotOptions): FlowCanvasSnapshot | Promise<FlowCanvasSnapshot>;
  glyphOutlines(
    fontId: FlowIdentity,
    glyphIds: readonly number[] | Uint16Array,
  ): FlowGlyphOutlines | Promise<FlowGlyphOutlines>;
  hitTest(x: number, y: number, token: FlowTokenInput): FlowHit | Promise<FlowHit>;
}
/** May lower the defaults, never raise them. Counts bound retained/processed
 * structures, not exact browser allocator overhead or GPU memory. */
export interface FlowCanvasLimits {
  maxPixels?: number; // 16,777,216 pixels per surface; staging and target coexist.
  maxScannedItems?: number; // 500,000 candidate visits across indexed pages, or the full legacy inventory.
  maxVisibleItems?: number; // 10,000
  maxGlyphs?: number; // 50,000
  maxDrawCommands?: number; // 2,000,000 including display paths and repeated glyph drawing.
  maxCachedGlyphs?: number; // 2,048
  maxCachedCommands?: number; // 262,144
  maxFrameCommands?: number; // 1,048,576 across distinct glyph outlines and visible display paths.
  maxSourceTextUnits?: number; // 1,048,576 UTF-16 units in visible-Y host-positioned text.
}
export type FlowCanvasColor =
  | "background"
  | "text"
  | "heading"
  | "code"
  | "tok-kw"
  | "tok-ty"
  | "tok-fn"
  | "tok-st"
  | "tok-nu"
  | "tok-cm"
  | "tok-op"
  | "tok-pn"
  | "link"
  | "border"
  | "table-border"
  | "accent"
  | "quote"
  | "muted"
  | "strikethrough"
  | "selection";
export interface FlowCanvasOptions {
  /** Must return a fresh surface of exactly the requested pixel size, never
   * the target. Defaults to OffscreenCanvas, then a detached HTML canvas. */
  canvasFactory?: (pixelWidth: number, pixelHeight: number) => HTMLCanvasElement | OffscreenCanvas;
  limits?: FlowCanvasLimits;
  colors?: Partial<Record<FlowCanvasColor, string>>;
}
export interface FlowCanvasImage {
  readonly requestId: string;
  readonly destination: string;
  readonly altText: string;
  readonly isResolved: boolean;
  readonly bounds: FlowRect;
}
export interface FlowCanvasPaintOptions {
  /** Logical viewport size, not layout width. Reflow the session separately. */
  width?: number;
  height?: number;
  scrollX?: number;
  scrollY?: number;
  /** Explicit device-pixel ratio in (0, 8]; default 1, never read from ambient state. */
  pixelRatio?: number;
  token?: FlowTokenInput;
  /** Cancels paint waits and cooperative work; never terminates the worker/session. */
  signal?: AbortSignal;
  /** Called only for resolved image descriptors. Return an already-authorized,
   * decoded image or null for a placeholder. No fetching/decoding is implicit.
   * The renderer never closes returned caller-owned ImageBitmaps. */
  resolveImage?: (
    image: FlowCanvasImage,
    token: FlowToken,
  ) => CanvasImageSource | null | Promise<CanvasImageSource | null>;
  selection?: FlowTokenInput & { readonly rectangles: readonly FlowRect[] };
}
export interface FlowCanvasFrame extends FlowToken {
  readonly width: number;
  readonly height: number;
  readonly pixelRatio: number;
  readonly scrollX: number;
  readonly scrollY: number;
  readonly totalBounds: FlowRect;
  /** Full inventory, including clips omitted by indexed viewport queries. */
  readonly totalItems: number;
  readonly queryMode: "indexed-viewport" | "snapshot";
  /** Exact profile acknowledged across all pages used by this frame. */
  readonly shapingProfile: FlowCanvasShapingProfile;
  /** Native leaf visits across queries, or all legacy items. Excludes the
   * native index's initial construction and is not a timing measurement. */
  readonly scannedItems: number;
  /** Items actually returned to JavaScript, including non-ink context. */
  readonly receivedItems: number;
  readonly visibleItems: number;
  readonly glyphs: number;
  readonly missingImages: number;
}
/** Draw exact quadratic/cubic glyph outlines and native filled paths. The caller owns
 * the session, CSS dimensions, scrolling, accessibility DOM and navigation.
 * Async/preparation failures preserve the prior frame. A browser allocation or
 * final blit failure cannot be rolled back. Dispose/clear revoke shown pixels.
 */
export class FlowCanvasRenderer {
  constructor(canvas: HTMLCanvasElement | OffscreenCanvas, options?: FlowCanvasOptions);
  readonly disposed: boolean;
  readonly frame: FlowCanvasFrame | null;
  readonly cacheStats: Readonly<{ glyphs: number; commands: number }>;
  render(session: CanvasFlowSession, options?: FlowCanvasPaintOptions): Promise<FlowCanvasFrame>;
  /** Local logical viewport coordinates; not client coordinates or device pixels. */
  documentPoint(x: number, y: number): Readonly<{ x: number; y: number }> | null;
  hitTest(x: number, y: number): Promise<FlowHit>;
  clearCache(): void;
  clear(): void;
  /** Idempotent. Releases cached paths and pixels, never disposes the session. */
  dispose(): void;
}
