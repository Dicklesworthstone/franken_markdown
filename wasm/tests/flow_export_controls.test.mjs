// Production controls using EventTarget/Blob and explicit element/URL doubles.
// Native navigation, browser downloads and generated WASM are separate gates.

import assert from "node:assert/strict";
import test from "node:test";
import { createExportControls } from "../demo/flow_export_controls.mjs";

const gate = () => {
  let resolve, reject;
  const promise = new Promise((yes, no) => {
    resolve = yes;
    reject = no;
  });
  return { promise, resolve, reject };
};
const tick = () => new Promise((resolve) => setImmediate(resolve));
class Element extends EventTarget {
  disabled = false;
  hidden = false;
  value = "old";
  textContent = "";
  href = "";
  download = "";
  removeAttribute(key) {
    delete this[key];
  }
  click() {
    const event = new Event("click", { cancelable: true });
    this.dispatchEvent(event);
    return event;
  }
}
function fixture(readOptions, { allFormats = false } = {}) {
  const html = new Element(),
    pdf = new Element(),
    epub = new Element(),
    svg = new Element(),
    download = new Element(),
    status = new Element(),
    sourceEditor = new Element();
  const calls = [],
    created = [],
    revoked = [],
    token = { revision: "1", layoutRevision: "2" };
  let hold = null,
    error = null;
  const state = { status: "ready", frame: { ...token }, images: null };
  const result = {
    schemaVersion: 1,
    ...token,
    format: "pdf",
    mimeType: "application/pdf",
    bytes: new Uint8Array([1, 2]),
    diagnostics: [],
    font: "sans",
    sourceLengthBytes: 3,
    assetCount: 0,
    assetBytes: 0,
  };
  const controls = createExportControls({
    html,
    pdf,
    ...(allFormats ? { epub, svg } : {}),
    download,
    status,
    sourceEditor,
    readOptions,
    urls: {
      createObjectURL(blob) {
        created.push(blob);
        return `blob:test-${created.length}`;
      },
      revokeObjectURL(url) {
        revoked.push(url);
      },
    },
    async exportDocument(format, options, source) {
      calls.push({ format, options, source });
      if (hold) await hold.promise;
      if (error) throw error;
      return {
        ...result,
        format,
        mimeType: {
          pdf: "application/pdf", html: "text/html; charset=utf-8",
          epub: "application/epub+zip", svg: "image/svg+xml",
        }[format],
      };
    },
  });
  controls.update(state);
  return {
    html,
    pdf,
    epub,
    svg,
    download,
    status,
    sourceEditor,
    controls,
    calls,
    state,
    result,
    created,
    revoked,
    hold(value) {
      hold = value;
    },
    error(value) {
      error = value;
    },
  };
}
test("prepares an owned Blob, never auto-clicks, and makes a separate download available", async (t) => {
  const f = fixture();
  t.after(() => f.controls.dispose());
  let clicks = 0;
  f.download.addEventListener("click", () => clicks++);
  f.pdf.click();
  await tick();
  assert.equal(clicks, 0);
  assert.equal(f.download.hidden, false);
  assert.equal(f.download.download, "document.pdf");
  assert.equal(f.created[0].type, "application/pdf");
  assert.deepEqual(new Uint8Array(await f.created[0].arrayBuffer()), f.result.bytes);
  assert.deepEqual(f.calls[0], {
    format: "pdf",
    options: { pageNumbers: true, metadataEpochSeconds: 0, maxOutputBytes: 64 * 1024 * 1024 },
    source: "old",
  });
  assert.equal(f.download.click().defaultPrevented, false);
});
test("all publication downloads require the captured palette receipt", async t => {
  for (const format of ["html", "pdf", "epub", "svg"]) {
    const f = fixture(() => ({ appearance: "high-contrast-dark" }), { allFormats: true });
    t.after(() => f.controls.dispose());
    f.result.appearance = "high-contrast-dark";
    f[format].click(); await tick();
    assert.equal(f.calls[0].options.appearance, "high-contrast-dark");
    assert.equal(f.created.length, 1);
    assert.equal(f.download.click().defaultPrevented, false);
    f.result.appearance = "light";
    f[format].click(); await tick();
    assert.equal(f.created.length, 1, "wrong-palette output must not become a download");
    assert.equal(f.download.hidden, true);
    assert.match(f.status.textContent, /appearance/);
  }
});
test("all publication downloads require the applied source-policy receipt", async t => {
  for (const format of ["html", "pdf", "epub", "svg"]) {
    const f = fixture(undefined, { allFormats: true }); t.after(() => f.controls.dispose());
    Object.assign(f.state, { profile: "commonmark-gfm", smartPunctuation: true });
    Object.assign(f.result, { profile: "commonmark-gfm", smartPunctuation: true });
    f.controls.update(f.state);
    f[format].click(); await tick();
    assert.equal(f.created.length, 1);
    assert.equal(f.download.click().defaultPrevented, false);
    assert.equal(Object.hasOwn(f.calls[0].options, "smartPunctuation"), false);
    delete f.result.smartPunctuation;
    f[format].click(); await tick();
    assert.equal(f.created.length, 1, "a missing source-policy receipt cannot become a download");
    assert.equal(f.download.hidden, true);
    assert.match(f.status.textContent, /smart punctuation|source policy|smartPunctuation/i);
  }
});
test("source-policy changes invalidate pending and prepared downloads with identical revision tokens", async t => {
  const f = fixture(), held = gate(); t.after(() => f.controls.dispose());
  f.state.smartPunctuation = true; f.result.smartPunctuation = true; f.controls.update(f.state);
  f.hold(held); f.pdf.click();
  f.controls.update({ ...f.state, smartPunctuation: false });
  held.resolve(); await tick();
  assert.equal(f.created.length, 0);
  f.controls.update(f.state); f.hold(null); f.pdf.click(); await tick();
  assert.equal(f.created.length, 1);
  f.controls.update({ ...f.state, smartPunctuation: false });
  assert.equal(f.download.hidden, true);
  assert.deepEqual(f.revoked, ["blob:test-1"]);
  f.controls.update(f.state); f.pdf.click(); await tick();
  f.state.smartPunctuation = false;
  assert.equal(f.download.click().defaultPrevented, true, "unannounced policy edits are checked again on click");
  assert.equal(f.download.hidden, true);
});
test("default downloads refuse an unexpected selected source policy", async t => {
  const f = fixture(); t.after(() => f.controls.dispose());
  f.result.smartPunctuation = true; f.pdf.click(); await tick();
  assert.equal(f.created.length, 0); assert.equal(f.download.hidden, true);
});
test("palette changes cannot publish late exports or reuse a prepared download", async t => {
  const options = { appearance: "charcoal" }, f = fixture(() => options), held = gate();
  t.after(() => f.controls.dispose()); f.result.appearance = "charcoal";
  f.hold(held); f.pdf.click(); options.appearance = "dark";
  assert.equal(f.calls[0].options.appearance, "charcoal");
  held.resolve(); await tick();
  assert.equal(f.created.length, 0); assert.match(f.status.textContent, /STALE_OPTIONS/);
  options.appearance = "charcoal"; f.hold(null); f.pdf.click(); await tick();
  assert.equal(f.created.length, 1);
  options.appearance = "light";
  assert.equal(f.download.click().defaultPrevented, true);
  assert.equal(f.download.hidden, true);
});
test("unchanged nested paper, running logo and owned image settings produce a usable download", async (t) => {
  const payload = new Uint8Array([1, 2, 3]);
  const read = () => ({ page: { size: "a4", margins: { topPt: 48 } },
    running: { header: { image: { dest: "logo.png", position: "right", heightPt: 24 }, left: "{title}" } },
    pdfImages: [{ destination: "logo.png", bytes: new Uint8Array(payload) }] });
  const f = fixture(read);
  t.after(() => f.controls.dispose());
  f.pdf.click();
  await tick();
  assert.equal(f.created.length, 1);
  assert.equal(f.download.hidden, false);
  assert.equal(f.download.click().defaultPrevented, false);
  assert.deepEqual([...f.calls[0].options.pdfImages[0].bytes], [1, 2, 3]);
  payload[1] = 9;
  assert.equal(f.download.click().defaultPrevented, true);
  assert.equal(f.download.hidden, true);
  assert.deepEqual(f.revoked, ["blob:test-1"]);
});

test("nested running-image edits during preparation suppress publication of the earlier snapshot", async (t) => {
  const settings = { running: { header: { image: { dest: "logo", heightPt: 24 } } },
    pdfImages: [{ destination: "logo", bytes: new Uint8Array([1]) }] };
  const f = fixture(() => settings), hold = gate();
  t.after(() => f.controls.dispose());
  f.hold(hold);
  f.pdf.click();
  settings.running.header.image.heightPt = 30;
  hold.resolve();
  await tick();
  assert.equal(f.calls[0].options.running.header.image.heightPt, 24);
  assert.equal(f.created.length, 0);
  assert.match(f.status.textContent, /STALE_OPTIONS/);
});

test("new exports revoke the previous object URL and keep only one downloadable document", async (t) => {
  const f = fixture();
  t.after(() => f.controls.dispose());
  f.pdf.click();
  await tick();
  f.html.click();
  await tick();
  assert.deepEqual(f.revoked, ["blob:test-1"]);
  assert.equal(f.download.href, "blob:test-2");
  assert.equal(f.download.download, "document.html");
});
test("typing immediately revokes the old download, before any preview update", async (t) => {
  const f = fixture();
  t.after(() => f.controls.dispose());
  f.pdf.click();
  await tick();
  f.sourceEditor.value = "new";
  f.sourceEditor.dispatchEvent(new Event("input"));
  assert.equal(f.download.hidden, true);
  assert.deepEqual(f.revoked, ["blob:test-1"]);
  assert.equal(f.download.click().defaultPrevented, true);
});
test("programmatic source edits are caught again on download click", async (t) => {
  const f = fixture();
  t.after(() => f.controls.dispose());
  f.pdf.click();
  await tick();
  f.sourceEditor.value = "new without input event";
  assert.equal(f.download.click().defaultPrevented, true);
  assert.equal(f.download.hidden, true);
  assert.equal(f.revoked.length, 1);
});
test("late export after typing/restart/disposal is discarded without creating a URL", async () => {
  for (const change of [
    (f) => {
      f.sourceEditor.value = "new";
      f.sourceEditor.dispatchEvent(new Event("input"));
    },
    (f) => f.controls.update({ status: "idle", frame: null }),
    (f) => f.controls.dispose(),
  ]) {
    const f = fixture(),
      hold = gate();
    f.hold(hold);
    f.pdf.click();
    change(f);
    hold.resolve();
    await tick();
    assert.equal(f.created.length, 0);
    assert.equal(f.download.hidden, true);
    f.controls.dispose();
  }
});
test("one physical export at a time, even after invalidation; image loading disables admission", async (t) => {
  const f = fixture(),
    hold = gate();
  t.after(() => f.controls.dispose());
  f.hold(hold);
  f.pdf.click();
  f.controls.invalidate();
  f.html.click();
  assert.equal(f.calls.length, 1);
  hold.resolve();
  await tick();
  assert.equal(f.created.length, 0);
  f.controls.update({ ...f.state, images: { status: "loading" } });
  f.pdf.click();
  assert.equal(f.calls.length, 1);
});
test("scroll reuses downloads; new geometry revokes them", async (t) => {
  const f = fixture();
  t.after(() => f.controls.dispose());
  f.pdf.click();
  await tick();
  f.controls.update({ ...f.state, status: "busy" });
  assert.equal(f.download.hidden, false);
  f.controls.update({ ...f.state, frame: { revision: "1", layoutRevision: "3" } });
  assert.equal(f.download.hidden, true);
  assert.equal(f.revoked.length, 1);
});
test("a new image batch revokes a prepared download until a fresh export is ready", async t => {
  const f = fixture(); t.after(() => f.controls.dispose()); f.pdf.click(); await tick();
  f.controls.update({ ...f.state, images: { status: "loading" } });
  assert(f.download.hidden); assert.equal(f.download.click().defaultPrevented, true);
  assert.deepEqual(f.revoked, ["blob:test-1"]); assert(f.html.disabled);
  f.controls.update({ ...f.state, images: { status: "ready" } });
  assert(f.download.hidden); f.html.click(); await tick();
  assert.equal(f.download.hidden, false); assert.equal(f.download.click().defaultPrevented, false);
  assert.equal(f.download.download, "document.html");
});
test("an image batch begun during preparation cannot publish the earlier output", async t => {
  const f = fixture(), hold = gate(); t.after(() => f.controls.dispose()); f.hold(hold); f.pdf.click();
  f.controls.update({ ...f.state, images: { status: "loading" } }); hold.resolve(); await tick();
  assert.equal(f.created.length, 0); assert(f.download.hidden);
  f.controls.update({ ...f.state, images: { status: "ready" } }); f.hold(null); f.pdf.click(); await tick();
  assert.equal(f.created.length, 1); assert.equal(f.download.click().defaultPrevented, false);
});
test("download activation rechecks image loading even without an update notification", async t => {
  const f = fixture(); t.after(() => f.controls.dispose()); f.pdf.click(); await tick();
  f.state.images = { status: "loading" };
  assert.equal(f.download.click().defaultPrevented, true); assert(f.download.hidden);
  f.state.images = { status: "ready" }; f.controls.update(f.state); f.pdf.click(); await tick();
  assert.equal(f.download.click().defaultPrevented, false);
});
test("errors/diagnostics become inert text and disposal removes listeners and URLs", async () => {
  const f = fixture();
  f.error(Object.assign(new Error("<script>native</script>"), { code: "EXPORT_FAILED" }));
  f.pdf.click();
  await tick();
  assert(f.status.textContent.includes("<script>native</script>"));
  assert.equal(f.created.length, 0);
  f.error(null);
  f.result.diagnostics = [{ severity: "warning", start: 0, end: 1, message: "Review image" }];
  f.pdf.click();
  await tick();
  assert(f.status.textContent.includes("Review image"));
  f.controls.dispose();
  assert.equal(f.revoked.length, 1);
  const count = f.calls.length;
  f.pdf.click();
  await tick();
  assert.equal(f.calls.length, count);
  assert.equal(f.download.hidden, true);
});

test("applied publishing options are captured and frozen before renderer work", async (t) => {
  const settings = {
    title: "Current title",
    lang: "de-DE",
    toc: true,
    tocDepth: 3,
    baseFontSize: 13,
    pageNumbers: false,
  };
  const f = fixture(() => settings),
    hold = gate();
  t.after(() => f.controls.dispose());
  f.hold(hold);
  f.pdf.click();
  settings.title = "Later title";
  settings.baseFontSize = 18;
  assert.equal(f.calls[0].options.title, "Current title");
  assert.equal(f.calls[0].options.baseFontSize, 13);
  assert.equal(f.calls[0].options.pageNumbers, false);
  assert.equal(Object.isFrozen(f.calls[0].options), true);
  assert.equal(f.calls[0].options.metadataEpochSeconds, 0);
  hold.resolve();
  await tick();
  assert.equal(f.created.length, 0);
  assert.match(f.status.textContent, /STALE_OPTIONS/);
});
test("HTML receives its own options, not PDF-only typography", async (t) => {
  const f = fixture((format) =>
    format === "html"
      ? { darkMode: "disabled", title: "HTML title" }
      : { author: "PDF author", baseFontSize: 12 },
  );
  t.after(() => f.controls.dispose());
  f.html.click();
  await tick();
  f.pdf.click();
  await tick();
  assert.equal(f.calls[0].options.darkMode, "disabled");
  assert.equal(f.calls[0].options.author, undefined);
  assert.equal(f.calls[1].options.author, "PDF author");
  assert.equal(f.calls[1].options.darkMode, undefined);
});
test("unknown and unsafe publishing options fail before invoking the renderer", async () => {
  for (const options of [
    { allowRawHtml: true },
    { font: "serif" },
    { pdfImages: [{ destination: "logo", bytes: "invalid" }] },
    { lang: "bad tag" },
    { fitToPages: 0 },
    { baseFontSize: NaN },
  ]) {
    const f = fixture(() => options);
    f.pdf.click();
    await tick();
    assert.equal(f.calls.length, 0);
    assert.equal(f.created.length, 0);
    assert.match(f.status.textContent, /INVALID_OPTIONS/);
    assert.equal(f.sourceEditor.value, "old");
    f.controls.dispose();
  }
});
test("applying new settings revokes prepared downloads and rejects older pending exports", async (t) => {
  const f = fixture(() => ({ title: "Applied title" }));
  t.after(() => f.controls.dispose());
  f.pdf.click();
  await tick();
  f.controls.invalidate("Publishing settings changed.");
  assert.equal(f.download.hidden, true);
  assert.equal(f.revoked.length, 1);
  const hold = gate();
  f.hold(hold);
  f.pdf.click();
  f.controls.invalidate("New settings applied.");
  hold.resolve();
  await tick();
  assert.equal(f.created.length, 1);
  assert.equal(f.status.textContent, "New settings applied.");
});
test("download click catches publishing settings changes even without explicit invalidation", async (t) => {
  let title = "First";
  const f = fixture(() => ({ title }));
  t.after(() => f.controls.dispose());
  f.pdf.click();
  await tick();
  assert.equal(f.download.hidden, false);
  title = "Second";
  assert.equal(f.download.click().defaultPrevented, true);
  assert.equal(f.download.hidden, true);
  assert.equal(f.revoked.length, 1);
});
test("unapplied settings appearing during preparation suppress download publication", async (t) => {
  let pending = false;
  const f = fixture(() => {
    if (pending) throw new Error("unapplied");
    return {};
  });
  t.after(() => f.controls.dispose());
  const hold = gate();
  f.hold(hold);
  f.pdf.click();
  pending = true;
  hold.resolve();
  await tick();
  assert.equal(f.created.length, 0);
  assert.equal(f.download.hidden, true);
});


const publicationFormats = ["html", "pdf", "epub", "svg"];
const compositionTurn = () => new Promise((resolve) => setTimeout(resolve, 0));
for (const [format, mimeType] of [
  ["html", "text/html; charset=utf-8"], ["pdf", "application/pdf"],
  ["epub", "application/epub+zip"], ["svg", "image/svg+xml"],
]) {
  test("four-format publication prepares " + format + " with its own MIME and extension", async (t) => {
    const f = fixture((kind) => kind === "svg" ? { maxWidthPt: 900, toc: true } : { title: "Edition" },
      { allFormats: true });
    t.after(() => f.controls.dispose());
    let clicks = 0;
    f.download.addEventListener("click", () => clicks++);
    f[format].click();
    for (const name of publicationFormats) assert.equal(f[name].disabled, true);
    await tick();
    assert.equal(clicks, 0);
    assert.equal(f.calls.length, 1);
    assert.equal(f.calls[0].format, format);
    assert.equal(f.calls[0].source, "old");
    assert.equal(f.calls[0].options[format === "svg" ? "maxWidthPt" : "title"],
      format === "svg" ? 900 : "Edition");
    assert.equal(f.created[0].type, mimeType);
    assert.equal(f.download.download, "document." + format);
    assert.equal(f.download.click().defaultPrevented, false);
    for (const name of publicationFormats) assert.equal(f[name].disabled, false);
  });

  for (const finalInputBeforeEnd of [true, false]) {
    test("publication composition owns " + format + " through final input " +
      (finalInputBeforeEnd ? "before" : "after") + " compositionend", async (t) => {
      const f = fixture(undefined, { allFormats: true });
      t.after(() => f.controls.dispose());
      f[format].click();
      await tick();
      f.sourceEditor.dispatchEvent(new Event("compositionstart"));
      assert.equal(f.download.hidden, true);
      assert.deepEqual(f.revoked, ["blob:test-1"]);
      for (const name of publicationFormats) {
        assert.equal(f[name].disabled, true);
        f[name].click(); // Programmatic events must also respect ownership.
      }
      assert.equal(f.calls.length, 1);
      const finalInput = () => {
        f.sourceEditor.value = "new";
        f.sourceEditor.dispatchEvent(new Event("input"));
      };
      if (finalInputBeforeEnd) finalInput();
      f.sourceEditor.dispatchEvent(new Event("compositionend"));
      if (!finalInputBeforeEnd) finalInput();
      f[format].click();
      assert.equal(f.calls.length, 1);
      await compositionTurn();
      f[format].click();
      await tick();
      assert.equal(f.calls.length, 2);
      assert.equal(f.calls[1].source, "new");
      assert.equal(f.download.hidden, false);
    });
  }
}

test("starting composition retires an in-flight publication even when source text is unchanged", async (t) => {
  const f = fixture(undefined, { allFormats: true }), hold = gate();
  t.after(() => f.controls.dispose());
  f.hold(hold);
  f.epub.click();
  f.sourceEditor.dispatchEvent(new Event("compositionstart"));
  f.sourceEditor.dispatchEvent(new Event("compositionend"));
  await compositionTurn();
  for (const name of publicationFormats) {
    assert.equal(f[name].disabled, true);
    f[name].click();
  }
  assert.equal(f.calls.length, 1);
  hold.resolve();
  await tick();
  assert.equal(f.created.length, 0);
  assert.equal(f.download.hidden, true);
  f.hold(null);
  f.svg.click();
  await tick();
  assert.equal(f.calls.length, 2);
  assert.equal(f.download.download, "document.svg");
});

test("a replacement composition and disposal cannot be unlocked by an older completion task", async () => {
  const f = fixture(undefined, { allFormats: true });
  f.sourceEditor.dispatchEvent(new Event("compositionstart"));
  f.sourceEditor.dispatchEvent(new Event("compositionend"));
  f.sourceEditor.dispatchEvent(new Event("compositionstart"));
  await compositionTurn();
  for (const name of publicationFormats) assert.equal(f[name].disabled, true);
  f.sourceEditor.dispatchEvent(new Event("compositionend"));
  f.controls.dispose();
  const status = f.status.textContent;
  await compositionTurn();
  for (const name of publicationFormats) {
    assert.equal(f[name].disabled, true);
    f[name].click();
  }
  assert.equal(f.calls.length, 0);
  assert.equal(f.status.textContent, status);
  assert.equal(f.download.hidden, true);
});

for (const format of ["epub", "svg"]) {
  test("new publication format " + format + " keeps the single physical slot and rejects stale options", async (t) => {
    let depth = 2;
    const f = fixture(() => ({ toc: true, tocDepth: depth }), { allFormats: true });
    const hold = gate();
    t.after(() => f.controls.dispose());
    f.hold(hold);
    f[format].click();
    for (const name of publicationFormats) f[name].click();
    assert.equal(f.calls.length, 1);
    depth = 4; // Deliberately omit an input notification: final admission still checks.
    hold.resolve();
    await tick();
    assert.equal(f.created.length, 0);
    assert.match(f.status.textContent, /STALE_OPTIONS/);
    f.hold(null);
    f[format].click();
    await tick();
    assert.equal(f.calls[1].options.tocDepth, 4);
    assert.equal(f.download.hidden, false);
    f.controls.update({ ...f.state, images: { status: "loading" } });
    assert.equal(f.download.hidden, true);
    assert.deepEqual(f.revoked, ["blob:test-1"]);
    assert.equal(f.download.click().defaultPrevented, true);
  });
}

for (const [label, request, receipt] of [
  ["missing archival acknowledgement", { pdfA: "2b" }, {}],
  ["downgraded strict policy", { pdfA: "2b", pdfAStrict: true }, { pdfA: "2b", pdfAStrict: false }],
  ["unexpected archival output", {}, { pdfA: "2b", pdfAStrict: true }],
]) {
  test("download rejects " + label, async t => {
    const f = fixture(() => request);
    t.after(() => f.controls.dispose());
    Object.assign(f.result, receipt);
    f.pdf.click();
    await tick();
    assert.equal(f.download.hidden, true);
    assert.equal(f.created.length, 0);
    assert.match(f.status.textContent, /INVALID_WASM_RESPONSE/);
  });
}
