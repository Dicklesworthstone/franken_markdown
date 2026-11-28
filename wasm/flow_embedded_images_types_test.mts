import { FlowImageAssets, loadEmbeddedFlowImage } from "./flow-assets.js";
import type { FlowImageLoadContext, FlowImageOptions, ImageFlowSession } from "./flow-assets.js";
import type { FlowAssetRequest } from "./flow.js";

declare const session: ImageFlowSession;
declare const request: Readonly<FlowAssetRequest>;
const context: FlowImageLoadContext = { signal: new AbortController().signal, maxBytes: 65536 };
const bytes: Uint8Array | null = loadEmbeddedFlowImage(request, context);
const options: FlowImageOptions = { load: loadEmbeddedFlowImage, retainSourceBytes: true };
const manager = new FlowImageAssets(session, options);
// A host may veto an otherwise supported embedded image before choosing a loader.
const selective: FlowImageOptions = { load: (item, control) => item.altText === "hidden"
  ? null : loadEmbeddedFlowImage(item, control) };
void [bytes, manager, selective];
// @ts-expect-error loading requires a byte budget and cancellation context
loadEmbeddedFlowImage(request);
// @ts-expect-error source decoding never returns fetched Blob objects
const blob: Blob = loadEmbeddedFlowImage(request, context);
