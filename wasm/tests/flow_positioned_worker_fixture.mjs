// Actual worker transport of a supplied native artifact; no substitute shaping.
import { parentPort, workerData } from "node:worker_threads";
import { nativePositionedProvider } from "./flow_positioned_fixture.mjs";
const session = nativePositionedProvider(workerData.fixture, workerData.entry, workerData.indexed);
parentPort.on("message", async ({ id, method, args }) => {
  try {
    if (!["snapshot", "viewport", "glyphOutlines", "hitTest"].includes(method)) throw new Error("unsupported fixture operation");
    parentPort.postMessage({ id, value: await session[method](...args) });
  } catch (error) {
    parentPort.postMessage({ id, error: { code: error.code, message: error.message } });
  }
});
