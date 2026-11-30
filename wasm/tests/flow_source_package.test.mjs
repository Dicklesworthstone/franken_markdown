// Dependency and inventory checks, not browser or native renderer acceptance.

import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

const root = new URL("../../", import.meta.url);
const read = (path) => readFile(new URL(path, root), "utf8");
const demo = [
  "book_source_merge.mjs",
  "flow-source.js",
  "flow_document.mjs",
  "flow_project.mjs",
  "flow_project_controls.mjs",
  "flow_portable_project.mjs",
  "flow_image_state.mjs",
  "flow_render_settings.mjs",
  "flow_draft_store.mjs",
  "flow_draft_session.mjs",
  "flow_draft_controls.mjs",
];
test("manifest and both assemblers ship the complete source/recovery entrypoint", async () => {
  const manifest = JSON.parse(await read("wasm/package.json"));
  assert(manifest.sideEffects.includes("./demo/flow-source.js"));
  assert(manifest.files.includes("SOURCE.md"));
  assert(await read("wasm/SOURCE.md"));
  for (const name of demo) {
    assert(manifest.files.includes(`demo/${name}`));
    assert(await read(`wasm/demo/${name}`));
  }
  for (const name of ["check-wasm-package.sh", "dsr-wasm-package.sh"]) {
    const script = await read(`scripts/${name}`);
    const loops = [...script.matchAll(/for file in ([\s\S]*?); do\n([^]*?)\ndone/g)];
    assert(
      loops.some(
        (loop) => loop[1].split(/\s+/).includes("SOURCE.md") && loop[2].includes('cp "wasm/$file"'),
      ),
    );
    for (const file of demo)
      assert(
        loops.some(
          (loop) => loop[1].split(/\s+/).includes(file) && loop[2].includes('cp "wasm/demo/$file"'),
        ),
      );
  }
});
test("source controls have a separate script and their import graph never reaches WASM or preview code", async () => {
  const html = await read("wasm/demo/flow-canvas.html"),
    source = await read("wasm/demo/flow-source.js");
  assert(html.includes('<script type="module" src="./flow-source.js"></script>'));
  assert(html.includes('<script type="module" src="./flow-canvas.js"></script>'));
  for (const match of source.matchAll(/querySelector\("#([^"]+)"\)/g))
    assert(html.includes(`id="${match[1]}"`), match[1]);
  const visited = new Set();
  async function inspect(path) {
    if (visited.has(path)) return;
    visited.add(path);
    assert(!/pkg|worker|canvas|franken_markdown\.js/.test(path), path);
    const code = await read(path);
    for (const match of code.matchAll(/^import[\s\S]*? from "([^"]+)";/gm)) {
      assert(match[1].startsWith("."));
      const next = new URL(match[1], new URL(path, root));
      assert(next.href.startsWith(root.href));
      await inspect(next.href.slice(root.href.length));
    }
  }
  await inspect("wasm/demo/flow-source.js");
  assert(visited.has("wasm/flow_session.mjs"));
  assert.deepEqual([...visited].sort(), [
    "wasm/demo/book_source_merge.mjs",
    "wasm/demo/flow-source.js", "wasm/demo/flow_document.mjs",
    "wasm/demo/flow_draft_controls.mjs", "wasm/demo/flow_draft_session.mjs",
    "wasm/demo/flow_draft_store.mjs", "wasm/demo/flow_file_controls.mjs",
    "wasm/demo/flow_file_session.mjs", "wasm/demo/flow_image_state.mjs",
    "wasm/demo/flow_portable_project.mjs", "wasm/demo/flow_project.mjs",
    "wasm/demo/flow_project_controls.mjs", "wasm/demo/flow_render_settings.mjs",
    "wasm/demo/local_image_sources.mjs", "wasm/demo/source_commands.mjs",
    "wasm/demo/source_formatting.mjs", "wasm/flow_export.mjs", "wasm/flow_raster.mjs", "wasm/flow_session.mjs", "wasm/flow_svg.mjs",
    "wasm/pdf_page.mjs", "wasm/pdf_running.mjs",
    "wasm/render_typography.mjs",
  ]);
});
test("source replacement revokes native image ownership and image insertion notifies source observers", async () => {
  const code = await read("wasm/demo/flow-canvas.js");
  const handler = code.slice(
    code.indexOf('source.addEventListener("fmd-document-replaced"'),
    code.indexOf('source.addEventListener("input", update)'),
  );
  assert(handler.includes('files.value = ""'));
  assert(handler.includes("exportControls?.invalidate()"));
  assert(handler.includes("imageState.clearSelected()"));
  assert(handler.includes("event.imageOwnership !== before"));
  assert(code.includes('source.dispatchEvent(new Event("input", { bubbles: true }))'));
});
