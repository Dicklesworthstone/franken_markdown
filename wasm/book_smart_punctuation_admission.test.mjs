// Production source-policy capture and native acknowledgment. The explicit ABI
// double observes arguments; real parsing/rendering is tested in Rust.
import assert from "node:assert/strict";
import test from "node:test";
import { prepareBookInput, bookLinkOptions, bookSmartPunctuationReceipt } from "./book_session.mjs";
import { punctuationFixture } from "./tests/book_smart_punctuation_fixture.mjs";
import { bookInspectionOptions } from "./book_inspection.mjs";
import { prepareBookSourceRename } from "./book_source_rename.mjs";

const files = [{ path: "chapter.md", source: '"Before" -- ...' }];

test("old native books cannot silently ignore punctuation across publication and source operations", async () => {
  const { api, state } = punctuationFixture({ old: true });
  for (const method of ["createBook", "renderBookPdf", "renderBookEpub", "renderBookSite", "verifyBookPdf",
    "checkBookLinks", "checkBookSourceDiagnostics", "buildBookSearchIndex"])
    await assert.rejects(api[method](files, { smartPunctuation: true }), { code: "UNSUPPORTED_BOOK_SMART_PUNCTUATION" });
  await assert.rejects(api.renderBookChapterPreview(files, 0, { smartPunctuation: true }), { code: "UNSUPPORTED_BOOK_SMART_PUNCTUATION" });
  assert.equal(state.created, 0);
  for (const smartPunctuation of [undefined, false]) {
    const output = await api.renderBookPdf(files, { smartPunctuation });
    assert.equal(Object.hasOwn(output, "smartPunctuation"), false);
  }
});

test("book punctuation flags are strict and fail before resource access", () => {
  for (const smartPunctuation of [null, "true", 1, [], {}])
    assert.throws(() => prepareBookInput(files, { smartPunctuation,
      get images() { assert.fail("resources must not be read"); },
    }), { code: "INVALID_OPTIONS" });
});

for (const expandIncludes of [false, true]) for (const profile of [undefined, "commonmark-gfm", "gfm-plus"])
  test(`smart source policy is captured before loading: expand=${expandIncludes}, profile=${profile}`, async () => {
    let release;
    const hold = new Promise(resolve => { release = resolve; });
    const { api, state } = punctuationFixture({ load: () => hold });
    const source = structuredClone(files), resources = expandIncludes ? [{ path: "part.md", source: '\\"literal\\" --' }] : [];
    let reads = 0, enabled = true;
    const options = { profile, expandIncludes, includeSources: resources,
      get smartPunctuation() { reads++; return enabled; } };
    const pending = api.createBook(source, options);
    source[0].source = "Changed"; enabled = false; options.profile = "gfm-plus";
    if (resources.length) resources[0].source = "Changed include";
    release();
    const session = await pending;
    try {
      assert.equal(reads, 1); assert.equal(session.smartPunctuation, true);
      assert.deepEqual(state.policies, [{ profile, smartPunctuation: true, expanded: expandIncludes }]);
      const native = state.instances[0];
      assert.deepEqual(native.files, files);
      if (expandIncludes) assert.equal(native.includes[0].source, '\\"literal\\" --');
      for (const output of [session.renderPdf(), session.renderEpub(), session.renderSite(), session.verifyPdf(),
        session.renderChapterPreview(), session.searchIndex(), session.validateLinks(), session.sourceDiagnostics()]) {
        assert.equal(output.smartPunctuation, true); assert.equal(Object.isFrozen(output), true);
      }
    } finally { session.dispose(); }
    assert.equal(state.freed, 1);
  });

test("constructor acknowledgment is mandatory and a bad native handle is freed", async () => {
  const f = punctuationFixture({ mismatch: true });
  await assert.rejects(f.api.createBook(files, { smartPunctuation: true }), { code: "UNSUPPORTED_BOOK_SMART_PUNCTUATION" });
  assert.equal(f.state.created, 1); assert.equal(f.state.freed, 1);
});

test("construction setters cannot reset the admitted source policy", async () => {
  const f = punctuationFixture();
  f.NativeBook.prototype.setAuthoringProfile = function(profile) {
    this.settings.profile = profile; this.settings.smartPunctuation = false;
  };
  await assert.rejects(f.api.createBook(files, { profile: "commonmark-gfm", smartPunctuation: true }),
    { code: "UNSUPPORTED_BOOK_SMART_PUNCTUATION" });
  assert.equal(f.state.freed, 1);
});

for (const method of ["updateSources", "replaceSources"])
  test(`${method} cannot acknowledge source changes after dropping the parsed punctuation policy`, async () => {
    const f = punctuationFixture(), original = f.NativeBook.prototype[method];
    f.NativeBook.prototype[method] = function(...args) {
      const report = original.apply(this, args); this.settings.smartPunctuation = false; return report;
    };
    const session = await f.api.createBook(files, { smartPunctuation: true });
    assert.throws(() => session[method]([{ path: "chapter.md", source: '"Changed"' }]),
      { code: method === "updateSources" ? "INVALID_BOOK_UPDATE_REPORT" : "INVALID_BOOK_SOURCE_SET_REPORT" });
    assert.equal(f.state.freed, 1); assert.throws(() => session.renderPdf(), /disposed/);
    session.dispose(); assert.equal(f.state.freed, 1);
  });

test("retained policy changes are transactional and survive source updates and replacement", async () => {
  const { api, state } = punctuationFixture();
  const session = await api.createBook(files, { smartPunctuation: true });
  try {
    assert.equal(session.setSmartPunctuation(false), session);
    assert.equal(session.smartPunctuation, false); assert.equal(session.sourceRevision, 0);
    assert.equal(Object.hasOwn(session.renderSite(), "smartPunctuation"), false);
    state.rejectPolicy = true;
    assert.throws(() => session.setSmartPunctuation(true), { code: "FIXTURE_REBUILD" });
    assert.equal(session.smartPunctuation, false); assert.equal(session.sourceRevision, 0);
    state.rejectPolicy = false;
    session.setSmartPunctuation(true);
    session.updateSources([{ path: "chapter.md", source: '"Updated" -- ...' }]);
    assert.equal(session.smartPunctuation, true); assert.equal(session.sourceRevision, 1);
    session.replaceSources([{ path: "next.md", source: '"Next"' }]);
    assert.equal(session.smartPunctuation, true); assert.equal(session.sourceRevision, 2);
    assert.equal(session.renderSite().smartPunctuation, true);
    assert.equal(session.searchIndex().smartPunctuation, true);
    for (const value of [undefined, null, 1, "false"])
      assert.throws(() => session.setSmartPunctuation(value), { code: "INVALID_OPTIONS" });
  } finally { session.dispose(); }
});

test("a setter that acknowledges no source change cannot relabel existing AST output", async () => {
  const { api, state } = punctuationFixture();
  const session = await api.createBook(files);
  state.ignorePolicy = true;
  assert.throws(() => session.setSmartPunctuation(true), { code: "UNSUPPORTED_BOOK_SMART_PUNCTUATION" });
  assert.equal(state.freed, 1);
  assert.throws(() => session.renderSite(), /disposed/);
  session.dispose(); assert.equal(state.freed, 1);
});

test("source-only captures preserve policy without reading asset or presentation getters", async () => {
  const options = { smartPunctuation: true, profile: "commonmark-gfm" };
  for (const key of ["images", "fontAssets", "customCss", "page", "title"])
    Object.defineProperty(options, key, { get() { assert.fail(key + " must not be read"); } });
  assert.deepEqual(bookLinkOptions(options), { smartPunctuation: true, profile: "commonmark-gfm",
    includeSources: undefined, expandIncludes: undefined });
  const { api } = punctuationFixture();
  for (const method of ["checkBookLinks", "checkBookSourceDiagnostics", "buildBookSearchIndex"])
    assert.equal((await api[method](files, options)).smartPunctuation, true);
});

test("punctuation receipts reject stale, malformed, inherited and accessor acknowledgments", () => {
  for (const value of [{}, { smartPunctuation: false }, { smartPunctuation: "true" },
    Object.create({ smartPunctuation: true }), { get smartPunctuation() { assert.fail("getter"); } }])
    assert.throws(() => bookSmartPunctuationReceipt(value, true), { code: "UNSUPPORTED_BOOK_SMART_PUNCTUATION" });
  assert.throws(() => bookSmartPunctuationReceipt({ smartPunctuation: true }, false), { code: "UNSUPPORTED_BOOK_SMART_PUNCTUATION" });
  assert.deepEqual(bookSmartPunctuationReceipt({ smartPunctuation: true }, true), { smartPunctuation: true });
});

test("original-source inspection and rename explicitly refuse the unavailable parse policy", () => {
  assert.throws(() => bookInspectionOptions({ smartPunctuation: true }), { code: "INVALID_OPTIONS" });
  assert.throws(() => prepareBookSourceRename(files, "chapter.md", "new.md", { smartPunctuation: true }),
    { code: "UNSUPPORTED_BOOK_RENAME_POLICY" });
  assert.deepEqual(bookInspectionOptions({ smartPunctuation: false }), {});
});

test("omitted, undefined and false book punctuation retain identical input captures", () => {
  const baseline = prepareBookInput(files);
  for (const smartPunctuation of [undefined, false]) {
    const captured = prepareBookInput(files, { smartPunctuation });
    assert.deepEqual(captured, baseline);
    assert.equal(Object.hasOwn(captured.options, "smartPunctuation"), false);
  }
});
