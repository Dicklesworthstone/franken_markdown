// Compile-only public appearance contract across direct and worker publications.
import { renderHtml, renderPdf, renderSvg, renderEpub, verifyPdf, renderInteractiveHtml,
  renderBookPdf as renderLegacyBookPdf, type FmdAppearance } from "./franken_markdown.js";
import { createWorkerRenderer } from "./document-worker.js";
import type { FlowSession, FlowExportResult, FlowPdfVerificationResult } from "./flow.js";
import type { WorkerFlowSession } from "./flow-worker.js";
import { createBook } from "./book.js";
import type { FmdOfflineWorkspaceOptions } from "./interactive.js";
import type { FmdNativeWorkspaceOptions } from "./native_workspace.js";
import type { FmdView, FmdRenderedDetail } from "./fmd-view.js";

declare const flow: FlowSession;
declare const workerFlow: WorkerFlowSession;
declare const component: FmdView;
component.addEventListener("fmd-rendered", event => {
  const detail: FmdRenderedDetail = event.detail;
  const palette: FmdAppearance | undefined = detail.appearance;
  void palette;
});
const worker = createWorkerRenderer();
const appearances: readonly FmdAppearance[] = ["auto", "light", "dark", "charcoal",
  "high-contrast-light", "high-contrast-dark"];
for (const appearance of appearances) {
  for (const render of [renderHtml, renderPdf, renderSvg, renderEpub, renderInteractiveHtml]) {
    const result = await render("# Source", { appearance });
    const receipt: FmdAppearance | undefined = result.appearance;
    void receipt;
  }
  const report = await verifyPdf("# Source", { appearance });
  const palette: FmdAppearance | undefined = report.appearance;
  const fromWorker = await worker.renderPdf("# Source", { appearance, page: { size: "a4" } });
  const workerPalette: FmdAppearance | undefined = fromWorker.appearance;
  const editable = await worker.renderInteractiveHtml("# Source", {appearance, profile: "commonmark-gfm"});
  const editablePalette: FmdAppearance | undefined = editable.appearance;
  await worker.publish("# Source", [{ format: "html", options: { appearance } },
    { format: "pdf", options: { appearance } }, { format: "svg", options: { appearance } },
    { format: "epub", options: { appearance } }]);
  await worker.verifyPdf("# Source", { appearance });
  const exported: FlowExportResult = await flow.exportDocument("svg", { appearance }, flow.token);
  const verification: FlowPdfVerificationResult = await workerFlow.verifyPdf({ appearance }, workerFlow.token);
  const flowPalette: FmdAppearance | undefined = exported.appearance;
  const reportPalette: FmdAppearance | undefined = verification.report.appearance;
  const book = await createBook([{ path: "index.md", source: "# Source" }], { appearance });
  book.dispose();
  void [palette, workerPalette, editablePalette, flowPalette, reportPalette];
}
worker.dispose();

// @ts-expect-error Palette names are canonical and case-sensitive.
renderHtml("# Source", { appearance: "Dark" });
// @ts-expect-error Palette selection is not a boolean dark-mode switch.
worker.renderPdf("# Source", { appearance: true });
// @ts-expect-error Lightweight workspaces accept only the same canonical palettes.
renderInteractiveHtml("# Source", { appearance: "sepia" });
// @ts-expect-error Legacy root book PDF must use the appearance-capable ./book API.
renderLegacyBookPdf([{ path: "index.md", source: "# Source" }], { appearance: "dark" });
// Saved workspaces retain the same palette as their publications.
const offline: FmdOfflineWorkspaceOptions = { appearance: "dark" };
const native: FmdNativeWorkspaceOptions = { appearance: "dark" };
// @ts-expect-error Offline workspaces accept only the six canonical palettes.
const invalidOffline: FmdOfflineWorkspaceOptions = { appearance: "sepia" };
// @ts-expect-error Native workspaces accept only the six canonical palettes.
const invalidNative: FmdNativeWorkspaceOptions = { appearance: true };
void [offline, native];
