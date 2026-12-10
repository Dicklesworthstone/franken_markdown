// Browser books currently retain a literal parse policy. Refuse unsupported
// source punctuation through the actual shared adapter before loading WASM.
import assert from "node:assert/strict";
import test from "node:test";
import { createBookBindings, prepareBookInput } from "./book_session.mjs";

const files = [{ path: "chapter.md", source: '"Before" -- ...' }];

test("browser book source punctuation cannot be silently ignored by any publication entry", async () => {
  let loads = 0;
  const api = createBookBindings(() => { loads++; assert.fail("WASM must not load"); });
  for (const method of ["createBook", "renderBookPdf", "renderBookEpub", "renderBookSite", "verifyBookPdf"])
    await assert.rejects(api[method](files, { smartPunctuation: true }), { code: "INVALID_OPTIONS" });
  await assert.rejects(api.renderBookChapterPreview(files, 0, { smartPunctuation: true }), { code: "INVALID_OPTIONS" });
  assert.equal(loads, 0);
});

test("book punctuation flags are strict and fail before resource access", () => {
  for (const smartPunctuation of [true, null, "true", 1, [], {}])
    assert.throws(() => prepareBookInput(files, { smartPunctuation,
      get images() { assert.fail("resources must not be read"); },
    }), { code: "INVALID_OPTIONS" });
});

test("omitted, undefined and false book punctuation retain identical input captures", () => {
  const baseline = prepareBookInput(files);
  for (const smartPunctuation of [undefined, false]) {
    const captured = prepareBookInput(files, { smartPunctuation });
    assert.deepEqual(captured, baseline);
    assert.equal(Object.hasOwn(captured.options, "smartPunctuation"), false);
  }
});
