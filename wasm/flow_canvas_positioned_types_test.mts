import { FlowCanvasRenderer, HOST_POSITIONED_HORIZONTAL_PROFILE,
  type CanvasFlowSession, type HostPositionedCanvasFontRun, type HostPositionedCanvasTextItem,
  type HostPositionedCanvasSnapshot, type HostPositionedCanvasViewportPage,
  type FlowCanvasShapingProfile } from "@franken-suite/franken-markdown/flow-canvas";
import type { FlowSnapshot, FlowTextItem, FlowGlyphOutlines, FlowHit } from "@franken-suite/franken-markdown/flow";

declare const bundled: FlowSnapshot;
declare const text: FlowTextItem;
declare const captured: HostPositionedCanvasFontRun;
const run: HostPositionedCanvasFontRun = { ...captured, direction: "rtl", fontOrigin: "system" };
const positioned: HostPositionedCanvasTextItem = { ...text, baselineY: 22, fontRun: run };
const page: HostPositionedCanvasSnapshot = { ...bundled,
  shapingProfile: HOST_POSITIONED_HORIZONTAL_PROFILE, items: [positioned] };
declare const viewport: HostPositionedCanvasViewportPage;
declare const outlines: FlowGlyphOutlines;
declare const hit: FlowHit;
const provider: CanvasFlowSession = {
  disposed: false, token: page, layoutOptions: page.options, supportsViewport: true,
  snapshot: async () => page, viewport: async () => viewport,
  glyphOutlines: async () => outlines, hitTest: async () => hit,
};
const painter = new FlowCanvasRenderer(new OffscreenCanvas(1, 1), { limits: { maxSourceTextUnits: 1000 } });
const frame = await painter.render(provider);
const profile: FlowCanvasShapingProfile = frame.shapingProfile;
// @ts-expect-error A host profile cannot masquerade as native bundled Flow.
const native: FlowSnapshot = page;
// @ts-expect-error Host placement must carry an explicit finite baseline.
const noBaseline: HostPositionedCanvasTextItem = { ...text, fontRun: run };
// @ts-expect-error Host runs require glyphs even when ordinary snapshots may omit them.
const incomplete: HostPositionedCanvasFontRun = { ...run, glyphs: undefined };
// @ts-expect-error Captured faces are bundled or system; a name is not an outline provider.
const inventedOrigin: HostPositionedCanvasFontRun = { ...run, fontOrigin: "browser-auto" };
// @ts-expect-error Source clusters are immutable.
run.clusters[0].bytes[0] = 1;
// @ts-expect-error Direction is resolved before painting.
const unresolved: HostPositionedCanvasFontRun = { ...run, direction: "auto" };
void [native, noBaseline, incomplete, inventedOrigin, unresolved, profile];
painter.dispose();
