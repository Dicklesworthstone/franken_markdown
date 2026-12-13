import {
  createWorkerFlowSession,
  type FlowSnapshot,
  type FlowToken,
  type FlowWorkerEndpoint,
} from "@franken-suite/franken-markdown/flow-worker";

const worker: FlowWorkerEndpoint = new Worker(new URL("./flow_worker.js", import.meta.url), {
  type: "module",
});
worker.terminate();
const session = await createWorkerFlowSession(
  "# Guide",
  { viewportWidth: 360, smartPunctuation: true },
  { maxPendingOperations: 8 },
);
const sourcePolicy: boolean = session.smartPunctuation;
const control = { signal: new AbortController().signal, timeoutMs: 10000 };
const token: FlowToken = await session.edit(
  0,
  0,
  "Before\n\n",
  { expectedRevision: session.revision },
  control,
);
await session.reflow({ viewportWidth: 720 }, token);
const page: FlowSnapshot = await session.snapshot({ glyphs: true });
const snapshotPolicy: true | undefined = page.smartPunctuation;
const publication = await session.exportDocument("pdf", undefined, session.token);
const publicationPolicy: true | undefined = publication.smartPunctuation;
const verified = await session.verifyPdf({}, session.token);
const verificationPolicy: true | undefined = verified.smartPunctuation;
const nativePolicy: true | undefined = verified.report.smartPunctuation;
void [sourcePolicy, snapshotPolicy, publicationPolicy, verificationPolicy, nativePolicy];
await session.hitTest(10, 20, page);
for await (const next of session.pages({ limit: 16 }, control)) {
  next.items.forEach((item) => item.bounds);
}
const source: string = await session.getSource();
void source;
// @ts-expect-error Worker operations are asynchronous, not synchronous snapshots.
const wrongPage: FlowSnapshot = session.snapshot();
// @ts-expect-error Numbers are not lossless revision identities.
await session.edit(0, 0, "x", { expectedRevision: 1 });
// @ts-expect-error There is no speculative synchronous source property.
void session.source;
// @ts-expect-error A stale-default token is never implicit for mutations.
await session.reflow({ viewportWidth: 400 });
// @ts-expect-error Null is not a source punctuation policy.
await createWorkerFlowSession("x", { smartPunctuation: null });
// @ts-expect-error A retained source policy is immutable.
session.smartPunctuation = false;
// @ts-expect-error Publication inherits its session's source policy.
await session.exportDocument("pdf", { smartPunctuation: false }, session.token);
// @ts-expect-error Verification inherits its session's source policy.
await session.verifyPdf({ smartPunctuation: true }, session.token);
session.dispose();
