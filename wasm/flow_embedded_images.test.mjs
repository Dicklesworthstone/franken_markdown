// Production source decoding, image admission and export ownership. Session,
// bitmap and renderer doubles do not claim generated-WASM or browser pixels.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { FlowImageAssets, loadEmbeddedFlowImage } from "@franken-suite/franken-markdown/flow-assets";
import { FLOW_IMAGE_DESTINATION_LIMIT, flowImageDestinationBytes, rasterInfo } from "./flow_raster.mjs";
import { normalizeFlowExportImages, withFlowExports } from "./flow_export.mjs";
import { deferred, image, Session } from "./tests/flow_image_fixtures.mjs";

const utf8 = value => new TextEncoder().encode(value);
const limits = { maxAssetBytes: 8 * 1024 * 1024, maxDimension: 8192, maxImagePixels: 16777216 };
const context = (maxBytes = limits.maxAssetBytes) => ({ signal: new AbortController().signal, maxBytes });
const code = expected => error => error.code === expected;
const png = new Uint8Array(Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+j2ioAAAAASUVORK5CYII=", "base64"));
const gif = new Uint8Array(Buffer.from(readFileSync(new URL(
  "../tests/fixtures/gif/animated-colors.base64", import.meta.url), "utf8").replace(/\s/g, ""), "base64"));
const jpeg = new Uint8Array(Buffer.from(readFileSync(new URL(
  "../tests/fixtures/jpeg-cmyk-swatches.hex", import.meta.url), "utf8").replace(/\s/g, ""), "hex"));
const svg = utf8('<?xml version="1.0"?>\n<!-- preserve source -->' +
  '<svg viewBox="0 0 8 4"><title>Café 😀 +</title><rect width="8" height="4" fill="red"/></svg>');
const base64 = bytes => Buffer.from(bytes).toString("base64");
const percent = bytes => [...bytes].map(byte => "%" + byte.toString(16).padStart(2, "0")).join("");
const uri = (bytes, mime = "image/png") => `data:${mime};base64,${base64(bytes)}`;
const formats = { html: "text/html; charset=utf-8", pdf: "application/pdf",
  epub: "application/epub+zip", svg: "image/svg+xml" };

function fixture(urls, options = {}) {
  const session = new Session(urls.length), decoded = [], rendered = [];
  session.requests.forEach((request, index) => { request.url = urls[index]; });
  const inventory = session.requests.map(request => ({
    kind: "image", requestId: request.id, destination: request.url,
  }));
  session.source = urls.map(url => `![image](<${url}>)`).join("\n\n");
  session.snapshot = ({ offset, limit }) => {
    const items = inventory.map(item => ({ ...item,
      isResolved: session.writes.some(write => write.requestId === item.requestId),
    }));
    const end = Math.min(offset + limit, items.length);
    return { schemaVersion: 1, ...session.token, offset, total: items.length,
      nextOffset: end < items.length ? end : null, items: items.slice(offset, end) };
  };
  session.assetBytes = id => session.writes.findLast(write => write.requestId === id)?.bytes ?? null;
  const manager = new FlowImageAssets(session, {
    load: loadEmbeddedFlowImage, retainSourceBytes: true,
    decode: async (blob, info) => {
      decoded.push({ bytes: new Uint8Array(await blob.arrayBuffer()), info, type: blob.type });
      return image(info.width, info.height);
    }, ...options,
  });
  const renderers = Object.fromEntries(Object.entries(formats).map(([format, mimeType]) => [
    format, async (source, settings) => {
      rendered.push({ format, source, settings });
      return { format, mimeType, bytes: utf8(`render-double:${format}`), diagnostics: [] };
    },
  ]));
  return { session, manager, decoded, rendered, api: withFlowExports(session, renderers) };
}

test("public embedded loader matches native base64, percent and UTF-8 source forms", () => {
  for (const [mime, bytes] of [["image/png", png], ["image/jpeg", jpeg], ["image/gif", gif], ["image/svg+xml", svg]]) {
    const encoded = base64(bytes);
    for (const url of [uri(bytes, mime), `data:${mime},${percent(bytes)}`,
      `DATA:${mime.toUpperCase()};CHARSET=UTF-8;BASE64,${percent(utf8(encoded))}`]) {
      const result = loadEmbeddedFlowImage({ url }, context(bytes.length));
      assert.deepEqual(result, bytes);
      assert.equal(result.byteLength, result.buffer.byteLength, "allocate exactly the measured bytes");
      assert.throws(() => loadEmbeddedFlowImage({ url }, context(bytes.length - 1)), code("ASSET_BYTE_LIMIT"));
    }
  }
  const text = '<svg width="2" height="3"><title>Café 😀 + %</title></svg>';
  assert.deepEqual(loadEmbeddedFlowImage({ url: "data:image/svg+xml;charset=utf-8," + text.replace("%", "%25") },
    context(utf8(text).length)), utf8(text));
  assert.deepEqual(loadEmbeddedFlowImage({ url: "data:image/png;base64,%41%51%3D%3D" }, context(1)), Uint8Array.of(1));
});

test("malformed headers, percent escapes and noncanonical base64 are rejected locally", () => {
  for (const payload of ["", "A", "AAAAA", "=AAA", "A===", "AB==", "AAB=", "AA==AAAA", "AA$=",
    "AA%", "AA==%41%41%41%41", "AQ==\n", "AQ%3D%3D=", "AQ-_", "AQ==%00", "éééé"]) {
    assert.throws(() => loadEmbeddedFlowImage({ url: "data:image/png;base64," + payload }, context()),
      code("INVALID_IMAGE"), payload);
  }
  for (const url of ["data:image/png;base64", "data:image/png;unknown,abc", "data:image/png;utf8,abc",
    "data:image/png;base64;base64,AA==", "data:image/png;base64;charset=utf-8,AA==",
    "data:image/png;charset=utf-8;charset=utf-8,abc", "data:image/svg+xml,%q0",
    "data:image/svg+xml,%0", "data:image/svg+xml,%", "data:image/svg+xml,\u0080"]) {
    assert.throws(() => loadEmbeddedFlowImage({ url }, context()), code("INVALID_IMAGE"), url);
  }
  for (const type of ["text/html", "image/webp", "image/avif", "application/xml"])
    assert.throws(() => loadEmbeddedFlowImage({ url: `data:${type};base64,${base64(png)}` }, context()),
      code("UNSUPPORTED_IMAGE"));
  assert.throws(() => loadEmbeddedFlowImage({ url: "data:image/svg+xml,\ud800" }, context()), code("ASSET_BYTE_LIMIT"));
});

test("explicit loaders may decline or replace an embedded request without implicit fallback", async t => {
  const destination = uri(png);
  const refused = fixture([destination], { load: () => null,
    decode: () => assert.fail("a host refusal reached the decoder") });
  const overridden = fixture([destination], { load: () => gif.slice() });
  t.after(() => { refused.manager.dispose(); overridden.manager.dispose(); });
  assert.deepEqual(await refused.manager.loadPending(), {
    revision: "1", loaded: 0, failed: 0, skipped: 1, errors: [],
  });
  await assert.rejects(refused.api.exportDocument("html", {}, refused.session.token), code("UNRESOLVED_EXPORT_ASSET"));
  assert.equal((await overridden.manager.loadPending()).loaded, 1);
  assert.equal(overridden.decoded[0].info.mime, "image/gif");
  await overridden.api.exportDocument("pdf", {}, overridden.session.token);
  assert.equal(overridden.rendered[0].settings.pdfImages[0].destination, destination);
  assert.deepEqual(overridden.rendered[0].settings.pdfImages[0].bytes, gif);
});

test("non-data destinations remain unauthorized and no URL is fetched", async t => {
  const original = globalThis.fetch;
  globalThis.fetch = () => assert.fail("the embedded loader must not fetch");
  t.after(() => { globalThis.fetch = original; });
  for (const url of ["https://example.test/image.png", "//example.test/image.png", "file:///tmp/a.png",
    "blob:local-image", "../image.png", "javascript:alert(1)"])
    assert.equal(loadEmbeddedFlowImage({ url }, context()), null);
  const f = fixture([uri(png), "https://example.test/image.png"]);
  t.after(() => f.manager.dispose());
  const report = await f.manager.loadPending();
  assert.equal(report.loaded, 1); assert.equal(report.skipped, 1);
  assert.equal(f.session.writes.length, 1);
  await assert.rejects(f.api.exportDocument("pdf", {}, f.session.token), code("UNRESOLVED_EXPORT_ASSET"));
});

test("all admitted containers retain exact originals through all four Flow export formats", async t => {
  const inputs = [[png, "image/png"], [jpeg, "image/jpeg"], [gif, "image/gif"], [svg, "image/svg+xml"]];
  const urls = inputs.map(([bytes, mime]) => uri(bytes, mime));
  const f = fixture(urls); t.after(() => f.manager.dispose());
  assert.equal((await f.manager.loadPending()).loaded, 4);
  for (const [index, [bytes, mime]] of inputs.entries()) {
    const delivery = f.session.writes.find(write => write.requestId === String(index + 1));
    assert.deepEqual(delivery.bytes, bytes);
    const preview = f.decoded.find(decoded => decoded.info.mime === mime), info = rasterInfo(bytes, limits);
    if (mime === "image/gif") {
      assert.deepEqual(preview.bytes, new Uint8Array([...bytes.subarray(0, info.firstFrameEnd), 0x3b]));
      assert(preview.bytes.length < bytes.length, "animation frames never enter the decoder");
    } else if (mime === "image/svg+xml") {
      assert.equal(new TextDecoder().decode(preview.bytes), info.preview);
      assert(!new TextDecoder().decode(preview.bytes).includes("preserve source"));
    } else assert.deepEqual(preview.bytes, bytes);
  }
  for (const format of Object.keys(formats)) {
    const result = await f.api.exportDocument(format, {}, f.session.token);
    assert.equal(result.assetCount, inputs.length);
    const call = f.rendered.at(-1);
    assert.equal(call.source, f.session.source);
    assert.deepEqual(call.settings.pdfImages.map(asset => asset.destination), urls);
    assert.deepEqual(call.settings.pdfImages.map(asset => asset.bytes), inputs.map(([bytes]) => bytes));
  }
});

test("byte, in-flight and pixel budgets still reject before decoder or native delivery", async t => {
  for (const [bytes, mime, settings, expected] of [
    [png, "image/png", { maxAssetBytes: png.length - 1 }, "ASSET_BYTE_LIMIT"],
    [png, "image/png", { maxInFlightBytes: png.length - 1 }, "ASSET_BYTE_LIMIT"],
    [gif, "image/gif", { maxImagePixels: 3 }, "ASSET_PIXEL_LIMIT"],
    [svg, "image/svg+xml", { maxDimension: 4 }, "ASSET_PIXEL_LIMIT"],
  ]) {
    const f = fixture([uri(bytes, mime)], { limits: settings,
      decode: () => assert.fail("over-budget image reached a decoder") });
    t.after(() => f.manager.dispose());
    const report = await f.manager.loadPending();
    assert.equal(report.failed, 1); assert.equal(report.errors[0].code, expected);
    assert.equal(f.session.writes.length, 0);
    assert.equal(f.manager.stats.inFlightBytes, 0); assert.equal(f.manager.stats.reservedPixels, 0);
  }
});

test("embedded active or external SVG content remains refused by production admission", async t => {
  for (const body of ['<script>alert(1)</script>', '<image href="https://example.test/image.png"/>',
    '<use href="https://example.test/image.svg#shape"/>', '<style>@import "https://example.test/a.css";</style>']) {
    const f = fixture(["data:image/svg+xml," + encodeURIComponent(`<svg width="2" height="2">${body}</svg>`)], {
      decode: () => assert.fail("unsupported SVG reached the decoder"),
    });
    t.after(() => f.manager.dispose());
    const report = await f.manager.loadPending();
    assert.equal(report.failed, 1); assert.equal(report.errors[0].code, "UNSUPPORTED_IMAGE");
    assert.equal(f.session.writes.length, 0);
  }
});

test("abort and revocation cannot publish late embedded bytes or leave a bitmap owned", async () => {
  const abort = new AbortController(); abort.abort();
  assert.throws(() => loadEmbeddedFlowImage({ url: uri(png) }, { signal: abort.signal, maxBytes: png.length }),
    { name: "AbortError" });
  const began = deferred(), finish = deferred(), bitmap = image(1, 1);
  const f = fixture([uri(png)], { decode: () => { began.resolve(); return finish.promise; } });
  const pending = f.manager.loadPending(), rejected = assert.rejects(pending, code("ASSET_REVOKED"));
  await began.promise; f.manager.clear(); finish.resolve(bitmap);
  await rejected; await f.manager.whenIdle();
  assert.equal(f.session.writes.length, 0); assert.equal(bitmap.closed, 1);
  assert.equal(f.manager.stats.inFlightBytes, 0); assert.equal(f.manager.stats.reservedPixels, 0);
  f.manager.dispose();
});

const longSvg = length => {
  const start = 'data:image/svg+xml,<svg width="1" height="1"><!--', end = '--></svg>';
  return start + "x".repeat(length - start.length - end.length) + end;
};

test("preview and export accept the same long destination up to exactly 64 KiB", async t => {
  const destination = longSvg(FLOW_IMAGE_DESTINATION_LIMIT);
  const f = fixture([destination]); t.after(() => f.manager.dispose());
  assert.equal((await f.manager.loadPending()).loaded, 1);
  assert.equal(flowImageDestinationBytes(destination), FLOW_IMAGE_DESTINATION_LIMIT);
  assert.equal(normalizeFlowExportImages([{ destination, bytes: f.session.writes[0].bytes }])[0].destination, destination);
  for (const format of Object.keys(formats)) {
    await f.api.exportDocument(format, {}, f.session.token);
    assert.equal(f.rendered.at(-1).settings.pdfImages[0].destination, destination);
  }
  const tooLong = destination + "x";
  assert.throws(() => loadEmbeddedFlowImage({ url: tooLong }, context()), code("ASSET_BYTE_LIMIT"));
  assert.throws(() => normalizeFlowExportImages([{ destination: tooLong, bytes: png }]), code("INVALID_OPTIONS"));
  const excessive = fixture([tooLong]); t.after(() => excessive.manager.dispose());
  await assert.rejects(excessive.manager.loadPending(), code("ASSET_PROTOCOL_ERROR"));
  assert.equal(excessive.session.writes.length, 0);
});

test("destination admission and aggregate export budget count UTF-8 bytes, not UTF-16 units", async t => {
  const oversized = "data:image/svg+xml," + "😀".repeat(16384);
  assert(oversized.length < FLOW_IMAGE_DESTINATION_LIMIT);
  assert.equal(flowImageDestinationBytes(oversized), null);
  assert.throws(() => loadEmbeddedFlowImage({ url: oversized }, context()), code("ASSET_BYTE_LIMIT"));
  assert.throws(() => normalizeFlowExportImages([{ destination: oversized, bytes: png }]), code("INVALID_OPTIONS"));
  assert.throws(() => normalizeFlowExportImages([
    { destination: "é".repeat(20000), bytes: png }, { destination: "中".repeat(10000), bytes: png },
  ]), code("BUDGET_EXCEEDED"));
  const f = fixture([longSvg(40000), longSvg(40001)]); t.after(() => f.manager.dispose());
  assert.equal((await f.manager.loadPending()).loaded, 2);
  await assert.rejects(f.api.exportDocument("svg", {}, f.session.token), code("BUDGET_EXCEEDED"));
  assert.equal(f.rendered.length, 0);
});
