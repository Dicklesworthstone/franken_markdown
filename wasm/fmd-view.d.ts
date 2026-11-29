/**
 * `<fmd-view>` web component type surface (bead uito).
 */
import type { FmdAppearance } from "./franken_markdown.js";

export interface FmdRenderedDetail {
  bytes: number;
  sourceLength: number;
  /** Explicit palette acknowledged by the renderer; absent for the default. */
  appearance?: FmdAppearance;
  diagnostics: Array<{
    severity: "warning" | "error";
    start: number;
    end: number;
    message: string;
  }>;
}

export interface FmdViewEventMap {
  /** Emitted by the current connected render after embedded fonts decode and HTML is published. */
  "fmd-rendered": CustomEvent<FmdRenderedDetail>;
  /** Current fetch, initialization, render, font or output failure; canceled work is silent. */
  "fmd-error": CustomEvent<{ error: string }>;
}

/**
 * Reactive source: a nonempty `src` attribute, otherwise the first
 * `script[type="text/markdown"]` child descendant or exact inline text.
 * Inline mutations and `src`/`font`/`dark-mode`/`profile`/`appearance` changes render the latest
 * snapshot. Superseded fetches and disconnection cancel publication; reconnect
 * renders current content. Failed engine initialization can be retried by a
 * subsequent source/options change or reconnect.
 * The document theme is scoped to the shadow host. Embedded body/mono faces
 * have per-render family names; replacing or disconnecting a view retires only
 * its registrations. A failed render/font load retains the previous view.
 * The optional `profile` attribute selects `commonmark-gfm` or `gfm-plus` for
 * both fetched and inline Markdown. Removing it restores the renderer default;
 * invalid/blank values or unsupported native bindings emit `fmd-error` without
 * falling back to a different dialect. Each render captures its own choice.
 * The optional `appearance` attribute selects `auto`, `light`, `dark`,
 * `charcoal`, `high-contrast-light` or `high-contrast-dark`. Fixed palettes take
 * precedence over `dark-mode`; omission restores the renderer default. Invalid
 * or unacknowledged selections emit `fmd-error` and retain the previous view.
 * A palette change retires pending fetch/render/font work before publication.
 *
 * Relative link/image URLs in fetched HTTP(S) Markdown resolve against the
 * final response URL, including redirects. Inline Markdown and opaque data/blob
 * sources retain ordinary host-relative URLs; explicit URL schemes and embedded
 * image data stay unchanged. Unmodified local-fragment clicks and native Enter
 * activation scroll and focus targets inside this component without changing
 * the host URL/history. Same-source path/query links with fragments are local;
 * external, modified, download and alternate-target links keep browser behavior.
 * The fmd-rendered byte count describes the original renderer result, before
 * view-only URL, selector and font adaptations.
 */
export interface FmdView extends HTMLElement {
  addEventListener<K extends keyof FmdViewEventMap>(
    type: K,
    listener: (this: FmdView, ev: FmdViewEventMap[K]) => void,
    options?: boolean | AddEventListenerOptions,
  ): void;
  addEventListener(
    type: string,
    listener: EventListenerOrEventListenerObject,
    options?: boolean | AddEventListenerOptions,
  ): void;
}

/**
 * Register `<fmd-view>` (idempotent). Auto-registered in browser globals on
 * import; call this explicitly for a non-global registry.
 */
export function registerFmdView(
  registry?: Pick<CustomElementRegistry, "define" | "get">,
): "fmd-view";
