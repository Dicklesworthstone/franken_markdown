import type {
  FlowAssetPage,
  FlowAssetRequest,
  FlowAssetResult,
  FlowPageOptions,
  FlowToken,
} from "./flow.js";
import type { FlowCanvasImage } from "./flow-canvas.js";
/** Satisfied by both FlowSession and WorkerFlowSession; neither is owned here. */
export interface ImageFlowSession {
  readonly disposed: boolean;
  readonly token: FlowToken;
  /** Optional on legacy sessions. Only true enables automatic coalescing. */
  readonly supportsAssetBatches?: boolean;
  /** When advertised, must complete every result in one atomic transaction. */
  provideAssets?(results: readonly FlowAssetResult[]): FlowToken | Promise<FlowToken>;
  pendingAssets(options?: FlowPageOptions): FlowAssetPage | Promise<FlowAssetPage>;
  provideAsset(result: FlowAssetResult): FlowToken | Promise<FlowToken>;
}
/** Defaults may only be lowered; these are structural budgets, not a browser
 * allocator/GPU sandbox. Host loader memory is outside these counters. */
export interface FlowImageLimits {
  maxConcurrentLoads?: number; // 4, including callbacks still running after abort.
  maxAssets?: number; // 256 pending/attempted per source generation.
  maxAssetBytes?: number; // 8 MiB per image AND per retained-payload delivery group.
  maxInFlightBytes?: number; // 16 MiB, including separate canonical SVG preview bytes.
  maxImagePixels?: number; // 16,777,216, including SVG's expanded embedded raster pixels, BEFORE decoding.
  maxRetainedPixels?: number; // 33,554,432 across retained bitmaps and complete pending decode reservations.
  maxDimension?: number; // 8,192 per dimension, before and after orientation.
}
export interface FlowImageLoadContext {
  readonly signal: AbortSignal;
  /** Enforce while reading, before returning bytes; no ambient fetch is used. */
  readonly maxBytes: number;
}
/** Explicitly authorize source-carried PNG/JPEG/GIF/SVG bytes, without I/O.
 * Accepts base64, percent-escaped bytes/base64 and literal UTF-8, with optional
 * charset=utf-8 before base64. Destinations are bounded to 64 KiB UTF-8; decoded
 * bytes are counted against context.maxBytes before allocation. Raw URL controls
 * must be percent-escaped. Returns null for other schemes; malformed/unsupported
 * data URLs throw FlowAssetError. Full container/pixel checks remain the asset
 * manager's responsibility. Never used as an automatic fallback after refusal. */
export function loadEmbeddedFlowImage(
  request: Readonly<FlowAssetRequest>,
  context: FlowImageLoadContext,
): Uint8Array | null;
export interface FlowImageDecodeContext {
  readonly signal: AbortSignal;
  readonly mime: "image/png" | "image/jpeg" | "image/gif" | "image/svg+xml";
  readonly width: number;
  readonly height: number;
  readonly pixels: number;
}
/** A host decoder transfers exclusive bitmap ownership to the manager. It
 * must not retain/mutate/close that bitmap; decode input is an immutable Blob. */
export interface OwnedFlowImage {
  readonly width: number;
  readonly height: number;
  close(): void;
}
export interface FlowImageStats {
  readonly revision: string | null;
  readonly images: number;
  readonly retainedPixels: number;
  readonly reservedPixels: number;
  readonly inFlightBytes: number;
  readonly attempted: number;
  readonly busy: boolean;
}
export interface FlowImageOptions {
  /** Authorize each request in its source generation, including base URI,
   * destination, redirects and credentials. Return null to decline. A loader
   * must bound its own I/O/allocation; bytes are snapshotted on receipt. */
  load: (
    request: Readonly<FlowAssetRequest>,
    context: FlowImageLoadContext,
  ) => Uint8Array | null | Promise<Uint8Array | null>;
  /** Defaults to createImageBitmap, with a detached Image/object-URL fallback
   * for static SVG on browsers that require it. Only admitted PNG/JPEG, a GIF
   * first frame, or a canonical bounded static SVG reaches this callback.
   * SVG may contain admitted PNG/JPEG and first-frame GIF data URLs; their
   * complete expanded pixel cost is reserved until this callback settles.
   * Original SVG/GIF bytes are retained separately for export. Return an
   * exclusively owned CanvasImageSource with close(). No destination is fetched. */
  decode?: (
    blob: Blob,
    context: FlowImageDecodeContext,
  ) => (CanvasImageSource & OwnedFlowImage) | Promise<CanvasImageSource & OwnedFlowImage>;
  /** Once per physically settled batch that attempted work or was aborted,
   * and on clear/dispose. Never once per image. Observer exceptions are ignored. */
  onChange?: (stats: FlowImageStats) => void;
  /** Opt-in encoded payload retention in the native session for HTML/PDF
   * export. Default false (dimension-only). Native payload budgets still apply.
   * clear/dispose only own bitmaps: revoke native bytes via reloadAssets or
   * session recreation before exporting after an authorization change. */
  retainSourceBytes?: boolean;
  limits?: FlowImageLimits;
  /** Whole-batch deadline; default 30,000 ms. 0 disables the deadline. */
  timeoutMs?: number;
}
export interface FlowImageReport {
  readonly revision: string;
  readonly loaded: number;
  readonly failed: number;
  readonly skipped: number;
  /** Does not expose source URLs, bytes, credentials or callback messages. */
  readonly errors: readonly { readonly requestId: string; readonly code: string }[];
}
export class FlowAssetError extends Error {
  readonly code: string;
  constructor(code: string, message: string, options?: ErrorOptions);
}
export class FlowImageAssets {
  constructor(session: ImageFlowSession, options: FlowImageOptions);
  readonly disposed: boolean;
  /** Physical work may outlive an aborted or timed-out public call. */
  readonly busy: boolean;
  readonly stats: FlowImageStats;
  /** Does not roll back an in-flight native delivery or terminate the worker.
   * One physical load run at a time; overlap throws ASSET_BUSY. Ready images
   * coalesce on batch-capable sessions without waiting for slow loaders. Each
   * native group is atomic, NOT the entire load run. A rejected group reports
   * all its members, never replays singles, and does not block other groups.
   * Legacy sessions retain serialized single-image delivery. */
  loadPending(options?: { signal?: AbortSignal }): Promise<FlowImageReport>;
  /** Wait for actual callback completion. A host ignoring abort may never settle. */
  whenIdle(): Promise<void>;
  /** Source changes revoke images automatically; reflows preserve them. */
  synchronize(): FlowToken;
  /** Borrow only for the matching current paint; the manager owns close(). */
  resolveImage(
    image: FlowCanvasImage,
    token: FlowToken,
  ): (CanvasImageSource & OwnedFlowImage) | null;
  /** Immediately revoke and close. Also clear the painter; call reloadAssets
   * on the session before reauthorizing previously resolved requests. */
  clear(): void;
  /** Closes bitmaps, discards late results; never disposes the session. */
  dispose(): void;
}
