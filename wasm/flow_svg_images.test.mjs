// Container/ownership regressions. Synthetic PNG/JPEG fixtures do not establish
// browser pixel fidelity; the separate real-browser image runner covers that.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { FlowImageAssets } from "./flow-assets.js";
import { rasterInfo } from "./flow_raster.mjs";
import { deferred, image, jpeg, png, Session } from "./tests/flow_image_fixtures.mjs";

const limits = { maxAssetBytes: 8 * 1024 * 1024, maxDimension: 8192, maxImagePixels: 16777216 };
const bytes = source => new TextEncoder().encode(source);
const data = (input, mime = "image/png") => `data:${mime};base64,${Buffer.from(input).toString("base64")}`;
const node = (href, extra = "", geometry = 'x="1" y="2" width="6" height="3"') =>
  `<image ${geometry} href="${href}" ${extra}/>`;
const svg = body => `<svg width="8" height="4">${body}</svg>`;
const admit = (source, options = {}) => rasterInfo(bytes(source), { ...limits, ...options });
const rejected = (source, code, reason) => assert.throws(() => admit(source), error =>
  error.code === code && (!reason || error.message.includes(reason)));
const animated = Uint8Array.from(Buffer.from(readFileSync(
  new URL("../tests/fixtures/gif/animated-colors.base64", import.meta.url), "utf8",
).replace(/\s/g, ""), "base64"));

test("self-contained PNG and baseline/progressive JPEG retain placement and exact raster bytes", () => {
  for (const [input, mime] of [[png(), "image/png"], [jpeg(), "image/jpeg"], [jpeg(2, 3, true), "image/jpeg"]]) {
    const url = data(input, mime);
    const info = admit(svg(node(url, 'preserveAspectRatio="xMidYMid slice" transform="translate(1 0)"')));
    assert.equal(info.mime, "image/svg+xml");
    assert.equal(info.width, 8); assert.equal(info.height, 4);
    assert.equal(info.pixels, 32);
    assert.equal(info.decodePixels, 38);
    assert(info.preview.includes(`href="${url}"`));
    assert(info.preview.includes('x="1" y="2" width="6" height="3"'));
    assert(info.preview.includes('preserveAspectRatio="xMidYMid slice"'));
    assert(info.preview.includes('transform="translate(1 0)"'));
  }
});

test("xlink, uppercase MIME, XML entities and escaped base64 become a single canonical data URL", () => {
  const input = png(), canonical = data(input);
  const escaped = canonical.replace("image/png", "IMAGE/PNG")
    .replace("base64,", "BASE64,").replace("iVBOR", "%69VBOR");
  const source = '<svg width="8" height="4" xmlns:xlink="http://www.w3.org/1999/xlink">'
    + `<image width="1in" height="12pt" x="-2pc" y=".1cm" xlink:href="${escaped.replace(/=/g, "&#61;")}"/></svg>`;
  const info = admit(source);
  assert(info.preview.includes(`href="${canonical}"`));
  assert(!info.preview.includes("xlink:"));
  assert(!info.preview.includes("%69"));
});

test("nested animated GIF admission validates the complete container but exposes one static frame", () => {
  const original = data(animated, "image/gif"), info = admit(svg(node(original)));
  const href = /<image[^>]+href="([^"]+)"/.exec(info.preview)[1];
  const preview = new Uint8Array(Buffer.from(href.split(",")[1], "base64"));
  const native = rasterInfo(animated, limits);
  assert.equal(preview.length, native.firstFrameEnd + 1);
  assert.deepEqual(preview.subarray(0, -1), animated.subarray(0, native.firstFrameEnd));
  assert.equal(preview.at(-1), 0x3b);
  assert.equal(rasterInfo(preview, limits).firstFrameEnd, preview.length - 1);
  assert(preview.length < animated.length);
  assert.equal(info.decodePixels, 36);
  const malformedLater = animated.slice();
  malformedLater[malformedLater.length - 1] = 0;
  rejected(svg(node(data(malformedLater, "image/gif"))), "INVALID_IMAGE");
});

test("remote, file, nested SVG, unknown MIME and hidden active payloads are refused", () => {
  for (const url of [
    "https://example.test/image.png", "//example.test/image.png", "file:///image.png", "image.png", "#image",
    "blob:captured", "javascript:alert(1)", "data:image/webp;base64,AA==", "data:text/html;base64,AA==",
    data(bytes('<svg width="1" height="1"><script>fail()</script></svg>'), "image/svg+xml"),
    "data:image/png;charset=utf-8;base64,AA==", "data:image/png,not-base64",
  ]) rejected(svg(node(url)), "UNSUPPORTED_IMAGE");
  for (const url of [
    data(bytes('<svg width="1" height="1"/>')),
    data(png(), "image/jpeg"), data(jpeg(), "image/gif"),
    "data:image/png;base64,AA=", "data:image/png;base64,AB==", "data:image/png;base64,AA==AA==",
    "data:image/png;base64,%zz", "data:image/png;base64, A A ==", "data:image/png;base64,",
  ]) rejected(svg(node(url)), "INVALID_IMAGE");
  rejected(svg(node(data(png()), 'onload="fail()"')), "UNSUPPORTED_IMAGE");
});

test("every incomplete raster prefix is rejected before embedded images can reach a browser", () => {
  for (const [input, mime] of [[png(), "image/png"], [jpeg(), "image/jpeg"], [animated, "image/gif"]]) {
    for (let size = 0; size < input.length; size++) {
      assert.throws(() => admit(svg(node(data(input.subarray(0, size), mime)))),
        error => ["INVALID_IMAGE", "UNSUPPORTED_IMAGE"].includes(error.code));
    }
  }
});

test("image geometry must use bounded finite lengths, positive dimensions and explicit aspect rules", () => {
  const href = data(png());
  for (const geometry of [
    '', 'width="6"', 'width="0" height="2"', 'width="-1" height="2"',
    'width="NaN" height="2"', 'width="1e999" height="2"',
    'width="100%" height="2"', 'width="auto" height="2"',
    'width="1em" height="2"', 'width="1e6in" height="2"',
    'x="1e7" width="6" height="3"', 'y="calc(1px)" width="6" height="3"',
  ]) rejected(svg(node(href, "", geometry)), "UNSUPPORTED_IMAGE");
  for (const ratio of ["none", "xMinYMax", "xMaxYMin meet", "xMidYMid slice"])
    assert(admit(svg(node(href, `preserveAspectRatio="${ratio}"`))).preview.includes(ratio));
  for (const ratio of ["", "inherit", "none slice", "xMidYMid url(#paint)"])
    rejected(svg(node(href, `preserveAspectRatio="${ratio}"`)), "UNSUPPORTED_IMAGE");
});

test("embedded dimensions and the complete SVG decode cost honor caller pixel limits", () => {
  rejected(svg(node(data(png(8193, 1)))), "ASSET_PIXEL_LIMIT");
  rejected(svg(node(data(png(8192, 8192)))), "ASSET_PIXEL_LIMIT");
  const source = svg(node(data(png(8, 4))));
  assert.equal(admit(source, { maxImagePixels: 64 }).decodePixels, 64);
  assert.throws(() => admit(source, { maxImagePixels: 63 }), { code: "ASSET_PIXEL_LIMIT" });
  assert.throws(() => admit(source, { maxDimension: 7 }), { code: "ASSET_PIXEL_LIMIT" });
});

test("use, masks, clipping and marker instances charge complete raster subtrees", () => {
  const raster = node(data(png(8, 4)), 'id="raster"');
  const copies = count => svg(`<defs>${raster}</defs>` + '<use href="#raster"/>'.repeat(count));
  assert.equal(admit(copies(2), { maxImagePixels: 128 }).decodePixels, 128);
  assert.throws(() => admit(copies(3), { maxImagePixels: 128 }), { code: "ASSET_PIXEL_LIMIT" });
  for (const [tag, property] of [["mask", "mask"], ["clipPath", "clip-path"]]) {
    const source = svg(`<defs><${tag} id="region">${raster}</${tag}></defs>`
      + `<rect width="8" height="4" ${property}="url(#region)"/>`);
    assert.equal(admit(source, { maxImagePixels: 96 }).decodePixels, 96);
    assert.throws(() => admit(source, { maxImagePixels: 95 }), { code: "ASSET_PIXEL_LIMIT" });
  }
  const marker = `<defs><marker id="m" markerWidth="6" markerHeight="3">${raster}</marker></defs>`;
  assert(admit(svg(marker + '<line marker-end="url(#m)"/>'), { maxImagePixels: 96 }));
  const fanout = svg(marker + '<path d="M0 0H' + '1 '.repeat(1000) + '" marker-mid="url(#m)"/>');
  assert.throws(() => admit(fanout, { maxImagePixels: 10000 }), { code: "ASSET_PIXEL_LIMIT" });
});

test("reused raster payloads also debit the unchanged expanded-content limit", () => {
  const payload = png(1, 1, [["tEXt", new Uint8Array(64000).fill(65)]]);
  const source = svg(`<defs>${node(data(payload), 'id="large"')}</defs>` + '<use href="#large"/>'.repeat(100));
  rejected(source, "UNSUPPORTED_IMAGE", "expanded content");
  const cycle = svg(`<g id="cycle">${node(data(png()))}<use href="#cycle"/></g>`);
  rejected(cycle, "UNSUPPORTED_IMAGE", "cyclic");
});

test("Flow retains original SVG animation bytes while its decoder sees a frozen owned raster preview", async () => {
  const source = bytes('<!-- original source -->' + svg(node(data(animated, "image/gif"))));
  const original = source.slice(), session = new Session();
  const bitmap = image(8, 4), parsed = rasterInfo(source, limits);
  const assets = new FlowImageAssets(session, {
    load: () => source, retainSourceBytes: true,
    decode: async (blob, context) => {
      assert.equal(context.mime, "image/svg+xml");
      assert.equal(context.pixels, 32);
      assert(!Object.hasOwn(context, "decodePixels"));
      assert.equal(assets.stats.reservedPixels, parsed.decodePixels);
      assert.equal(await blob.text(), parsed.preview);
      source.fill(0);
      return bitmap;
    },
  });
  try {
    const report = await assets.loadPending();
    assert.equal(report.loaded, 1); assert.equal(report.failed, 0);
    assert.deepEqual(session.writes[0].bytes, original);
    assert.equal(assets.stats.reservedPixels, 32);
    assert.equal(assets.stats.retainedPixels, 32);
  } finally { assets.dispose(); }
  assert.equal(bitmap.closed, 1);
  assert.equal(assets.stats.reservedPixels, 0);
});

test("simultaneous SVG decodes reserve embedded pixels and release scratch costs after completion", async () => {
  const source = bytes(svg(node(data(png(8, 4))))), began = deferred(), done = deferred();
  const session = new Session(2), bitmap = image(8, 4);
  let decodes = 0;
  const assets = new FlowImageAssets(session, {
    load: () => source, limits: { maxRetainedPixels: 100 },
    decode: () => { decodes++; began.resolve(); return done.promise; },
  });
  try {
    const pending = assets.loadPending();
    await began.promise;
    assert.equal(assets.stats.reservedPixels, 64);
    done.resolve(bitmap);
    const report = await pending;
    assert.equal(decodes, 1);
    assert.equal(report.loaded, 1); assert.equal(report.failed, 1);
    assert.equal(report.errors[0].code, "ASSET_PIXEL_LIMIT");
    assert.equal(assets.stats.reservedPixels, 32);
    assert.equal(assets.stats.retainedPixels, 32);
  } finally { done.resolve(bitmap); assets.dispose(); }
  assert.equal(assets.stats.reservedPixels, 0);
});

test("revocation keeps SVG decode reservations until a late bitmap physically settles", async () => {
  const source = bytes(svg(node(data(png(8, 4))))), began = deferred(), done = deferred();
  const session = new Session(), bitmap = image(8, 4);
  const assets = new FlowImageAssets(session, {
    load: () => source, retainSourceBytes: true,
    decode: () => { began.resolve(); return done.promise; },
  });
  const pending = assets.loadPending(), refused = assert.rejects(pending);
  await began.promise;
  assets.dispose();
  assert.equal(assets.stats.reservedPixels, 64);
  assert.equal(assets.busy, true);
  done.resolve(bitmap);
  await refused;
  await assets.whenIdle();
  assert.equal(bitmap.closed, 1);
  assert.equal(session.writes.length, 0);
  assert.equal(assets.stats.reservedPixels, 0);
  assert.equal(assets.stats.inFlightBytes, 0);
});
