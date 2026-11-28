// Real document facade and helpers with explicit generated-binding doubles.
// Native acceptance and image output are covered by the corresponding Rust gates.
import assert from "node:assert/strict";
import { copyFile, mkdir, mkdtemp, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import test from "node:test";

async function fixture() {
  const directory = await mkdtemp(join(tmpdir(), "fmd-embedded-abi-"));
  await mkdir(join(directory, "pkg"));
  await writeFile(join(directory, "package.json"), '{"type":"module"}');
  for (const file of ["franken_markdown.js", "pdf_page.mjs", "pdf_running.mjs", "render_typography.mjs"])
    await copyFile(new URL(file, import.meta.url), join(directory, file));
  const plain = ["renderEpubConfigured", "renderHtmlConfiguredAdvanced", "renderPdfConfiguredMulti",
    "renderSvgConfigured", "accessibilityAudit", "capabilities", "documentStats",
    "renderSemanticDiffHtml", "searchIndex", "semanticDiff"];
  const routes = [["renderHtmlConfiguredProfiled", "html", 22], ["renderPdfConfiguredProfiled", "pdf", 40],
    ["renderSvgConfiguredProfiled", "svg", 15], ["renderEpubConfiguredProfiled", "epub", 20]];
  await writeFile(join(directory, "pkg/franken_markdown.js"), `
    export const calls = [];
    export default async function init() {}
    function binding(name, format, count) {
      const fn = (...args) => {
        calls.push({ name, args });
        return { format, extension: format, sourceLength: new TextEncoder().encode(args[0]).length,
          mimeType: {html:"text/html; charset=utf-8",pdf:"application/pdf",svg:"image/svg+xml",epub:"application/epub+zip"}[format],
          bytes: new Uint8Array([1]), diagnosticsJson: () => "[]", free() {} };
      };
      Object.defineProperty(fn, "length", { value: count }); return fn;
    }
    ${plain.map(name => `export const ${name} = () => { throw new Error("unexpected ${name}"); };`).join("\n")}
    ${routes.map(([name, format, count]) => `export const ${name} = binding("${name}", "${format}", ${count});`).join("\n")}
  `);
  const api = await import(pathToFileURL(join(directory, "franken_markdown.js")));
  const native = await import(pathToFileURL(join(directory, "pkg/franken_markdown.js")));
  return { api, native };
}

for (const format of ["Html", "Pdf", "Svg", "Epub"]) {
  test(`${format} public facade preserves a 64 KiB embedded image key and its explicit payload`, async () => {
    const { api, native } = await fixture();
    const prefix = 'data:image/svg+xml,<svg width="1" height="1"><!--', suffix = '--></svg>';
    const destination = prefix + "x".repeat(65536 - prefix.length - suffix.length) + suffix;
    const bytes = Uint8Array.of(1, 2, 3), source = `![image](<${destination}>)`;
    await api[`render${format}`](source, { profile: "commonmark-gfm", pdfImages: [{ destination, bytes }] });
    const call = native.calls[0];
    assert.equal(call.args[0], source);
    const keys = call.args.find(argument => Array.isArray(argument) && argument.includes(destination));
    assert.deepEqual(keys, [destination]);
    assert(call.args.some(argument => argument instanceof Uint8Array && argument.length === bytes.length
      && argument.every((byte, index) => byte === bytes[index])));
    // Direct HTML already accepts arbitrary resource keys; Flow's own capture
    // bounds those before rendering. The other facades have native key guards.
    for (const pdfImages of format === "Html" ? [] : [
      [{ destination: destination + "x", bytes }],
      [{ destination: "é".repeat(32769), bytes }],
      [{ destination: "é".repeat(20000), bytes }, { destination: "中".repeat(10000), bytes }],
    ]) await assert.rejects(api[`render${format}`](source, { profile: "commonmark-gfm", pdfImages }), RangeError);
    assert.equal(native.calls.length, 1, "rejected keys never reach a native render binding");
  });
}
