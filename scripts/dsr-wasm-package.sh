#!/usr/bin/env bash
# DSR quality gate: fresh, retained WASM package; no cleanup or Actions.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
export RCH_CARGO_WRAPPER_BYPASS=1
export CARGO_HTTP_USER_AGENT='franken_markdown-build (+https://github.com/Dicklesworthstone/franken_markdown)'
TARGET_DIR="$(cargo metadata --no-deps --format-version 1 | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')"
mkdir -p "$ROOT/tests/artifacts/wasm"
ART="$(mktemp -d "$ROOT/tests/artifacts/wasm/dsr.XXXXXXXX")"
PACKAGE="$ART/package"
mkdir -p "$PACKAGE/pkg" "$PACKAGE/demo" "$ART/parity"
cargo build --no-default-features --lib
cargo build --no-default-features --target wasm32-unknown-unknown --lib
cargo build --profile wasm-release --no-default-features --features wasm-full --target wasm32-unknown-unknown --lib
wasm-bindgen "$TARGET_DIR/wasm32-unknown-unknown/wasm-release/franken_markdown.wasm" --target web --out-dir "$PACKAGE/pkg"
for file in franken_markdown.js franken_markdown.d.ts fmd-view.js fmd-view.d.ts \
  interactive.js interactive.d.ts interactive_runtime.mjs interactive_preview.mjs NATIVE_PREVIEW.md INTERACTIVE.md \
  native_workspace.js native_workspace.d.ts interactive_export.mjs NATIVE_WORKSPACE.md \
  native_source_project.mjs native_source_project_ui.mjs NATIVE_SOURCE_PROJECT.md \
  native_workspace_publisher.mjs native_source_project_open_worker.mjs native_source_project_open_ui.mjs \
  native_recovery_ui.mjs native_recovery_session.mjs native_recovery_store.mjs native_recovery_worker.mjs NATIVE_RECOVERY.md \
  native_pdf_proof.mjs native_pdf_proof_ui.mjs NATIVE_PDF_PROOF.md PDF_VERIFICATION.md \
  book_pdf_proof.mjs BOOK_PDF_PROOF.md BOOK_FONTS.md BOOK_IMAGES.md \
  book.js book.d.ts book_session.mjs book_search_index.mjs book_search_engine.mjs book_link_report.mjs book_pdf_verification.mjs book_source_diagnostics.mjs book_source_rename.mjs book_render_diagnostics.mjs book-worker.js book-worker.d.ts book_worker.mjs book_retained.mjs book_publication.mjs BOOK_PUBLICATION.md BOOK_EDITION.md book_worker_entry.js BOOK.md PORTABLE_BOOK.md LIBRARY.md PREVIEW.md BOOK_EDITING.md BOOK_DIRECTORY.md INSPECTION.md BOOK_SOURCE_RENAME.md book_inspection.mjs book_site_preview.mjs book_preview_frame.mjs flow.js flow.d.ts flow_session.mjs flow_asset_batch.mjs ASSET_BATCHES.md flow_outlines.mjs flow-canvas.js flow-canvas.d.ts CANVAS.md FLOW.md \
  flow_export.mjs EXPORT.md SOURCE.md FILES.md SETTINGS.md \
  flow-assets.js flow-assets.d.ts flow_raster.mjs flow_svg.mjs ASSETS.md \
  flow-reader.js flow-reader.d.ts flow_reading.mjs READER.md \
  flow-worker.js flow-worker.d.ts flow_worker.js flow_worker_session.mjs flow_worker_protocol.mjs worker_transport.mjs WORKER.md \
  document-inspector.js document-inspector.d.ts document_inspector.mjs document_inspector_worker.js DOCUMENT_INSPECTION.md \
  document-batch.js document-batch.d.ts document_batch.mjs DOCUMENT_BATCH.md \
  document_worker.mjs document_worker_entry.js document-worker.d.ts DOCUMENT_WORKER.md pdf_page.mjs pdf_running.mjs render_typography.mjs \
  package.json README.md; do
  cp "wasm/$file" "$PACKAGE/$file"
done
cp wasm/demo/review.html wasm/demo/revision_review.mjs wasm/demo/REVISION_REVIEW.md "$PACKAGE/demo/"
cp wasm/demo/document_lab.mjs "$PACKAGE/demo/"
cp wasm/demo/index.html wasm/demo/demo.js wasm/demo/web-component.html wasm/demo/sample.md "$PACKAGE/demo/"
cp wasm/demo/demo_workspace_runtime.mjs wasm/demo/demo_workspace_worker.mjs wasm/demo/demo_workspace_worker_entry.js "$PACKAGE/demo/"
cp wasm/demo/demo_file_controls.mjs "$PACKAGE/demo/"
cp wasm/demo/flow-canvas.html wasm/demo/flow-canvas.js wasm/demo/flow_canvas_navigation.mjs wasm/demo/external_link.mjs wasm/demo/flow_preview_controller.mjs wasm/demo/local_image_sources.mjs wasm/demo/flow_reading_controls.mjs wasm/demo/flow_preview_export.mjs wasm/demo/flow_export_controls.mjs wasm/demo/flow_pdf_verification_controls.mjs "$PACKAGE/demo/"
for file in book.html book.js book_pdf_controls.mjs book_collection.mjs book_font_assets.mjs book_font_authoring.mjs book_font_controls.mjs book_image_controls.mjs book_controls.mjs book_edition.mjs book_zip.mjs book_edition_controls.mjs book_library_store.mjs book_library_session.mjs book_library_controls.mjs book_preview_controls.mjs book_source_search.mjs book_source_rename.mjs book_source_history.mjs book_source_formatting.mjs book_file_session.mjs book_file_controls.mjs book_directory_session.mjs book_source_merge.mjs book_directory_controls.mjs book_source_archive.mjs book_source_archive_controls.mjs book_source_folder.mjs book_source_folder_controls.mjs book_search_controls.mjs book_reader_search_controls.mjs book_inspection_controls.mjs flow-source.js source_commands.mjs source_formatting.mjs SOURCE_FORMATTING.md flow_document.mjs flow_file_session.mjs flow_file_controls.mjs flow_render_settings.mjs flow_project.mjs flow_project_controls.mjs flow_image_state.mjs flow_portable_project.mjs FLOW_PORTABLE_PROJECT.md flow_draft_store.mjs flow_draft_session.mjs flow_draft_controls.mjs; do
  cp "wasm/demo/$file" "$PACKAGE/demo/$file"
done
cp examples/showcase.md "$ART/parity/showcase.md"
node wasm/smoke.mjs "$PACKAGE" "$PACKAGE/pkg/franken_markdown_bg.wasm" "$ART/parity" 1700000000 "$ART/parity/showcase.md"
node --test wasm/native_pdf_proof.test.mjs wasm/native_pdf_proof_package.test.mjs
node --test wasm/tests/book_font_authoring.test.mjs wasm/tests/book_font_controls.test.mjs wasm/tests/book_font_package.test.mjs
node --test wasm/tests/book_image_*.test.mjs
node --test wasm/tests/book_pdf*.test.mjs
node --test wasm/tests/book_retained_exports.test.mjs wasm/tests/book_publishing_retention.test.mjs
node --test wasm/tests/book_portable*.test.mjs
node --test wasm/tests/book_source_history*.test.mjs
node --test wasm/tests/book_source_rename*.test.mjs
node --test wasm/tests/book_search_index.test.mjs wasm/tests/book_search_worker.test.mjs wasm/tests/book_reader_search_controls.test.mjs wasm/tests/book_preview_controls.test.mjs
node --test wasm/tests/book_source_diagnostics.test.mjs
node --test wasm/tests/book_render_diagnostics.test.mjs
node --test wasm/tests/book_publication*.test.mjs
node --test wasm/tests/book_edition*.test.mjs
node --test wasm/tests/book_file_*.test.mjs
node --test wasm/tests/book_directory_*.test.mjs
node --test wasm/tests/book_source_archive*.test.mjs
node --test wasm/tests/book_source_folder*.test.mjs
node --test wasm/document_batch*.test.mjs wasm/document_publication.test.mjs
node --test wasm/document_comparison.test.mjs wasm/document_worker.test.mjs wasm/demo_worker.test.mjs wasm/pdf_page.test.mjs wasm/pdf_page_abi.test.mjs
node --experimental-vm-modules --test --test-concurrency=1 wasm/search_index_api.test.mjs wasm/document_search.test.mjs
node wasm/analysis_profile_smoke.mjs "$PACKAGE" "$PACKAGE/pkg/franken_markdown_bg.wasm"
node --test --test-concurrency=1 wasm/tests/demo_workspace*.test.mjs
node --test --test-concurrency=1 wasm/tests/demo_file_*.test.mjs
node --test wasm/tests/flow_project*.test.mjs wasm/tests/flow_source_entry.test.mjs wasm/tests/flow_source_package.test.mjs wasm/tests/flow_demo_package.test.mjs
node --test wasm/interactive.test.mjs wasm/interactive_runtime.test.mjs wasm/interactive_export.test.mjs wasm/native_workspace_page.test.mjs wasm/native_workspace_images.test.mjs wasm/native_workspace_settings.test.mjs wasm/native_workspace_source.test.mjs wasm/native_workspace_publishing.test.mjs
node --test wasm/interactive_preview.test.mjs wasm/native_workspace_preview.test.mjs wasm/native_workspace_preview_package.test.mjs
node --test wasm/native_workspace_export_worker.test.mjs wasm/native_workspace_exports.test.mjs
node wasm/native_workspace_smoke.mjs "$PACKAGE" "$ART/parity/native-workspace.html"
node wasm/document_worker_smoke.mjs "$PACKAGE" "$PACKAGE/pkg/franken_markdown_bg.wasm"
node --test wasm/document_inspector*.test.mjs
node wasm/document_inspector_smoke.mjs "$PACKAGE" "$PACKAGE/pkg/franken_markdown_bg.wasm"
node --test wasm/native_source_project*.test.mjs wasm/native_recovery*.test.mjs
node wasm/native_source_project_smoke.mjs "$PACKAGE" "$PACKAGE/pkg/franken_markdown_bg.wasm"
node wasm/document_publication_smoke.mjs "$PACKAGE" "$PACKAGE/pkg/franken_markdown_bg.wasm"
node wasm/flow_smoke.mjs "$PACKAGE" "$PACKAGE/pkg/franken_markdown_bg.wasm"
node wasm/flow_worker_smoke.mjs "$PACKAGE" "$PACKAGE/pkg/franken_markdown_bg.wasm"
node wasm/flow_outlines_smoke.mjs "$PACKAGE" "$PACKAGE/pkg/franken_markdown_bg.wasm"
node wasm/flow_export_smoke.mjs "$PACKAGE" "$PACKAGE/pkg/franken_markdown_bg.wasm"
node wasm/book_source_updates_smoke.mjs "$PACKAGE"
node wasm/site_publication_smoke.mjs "$PACKAGE"
node wasm/book_retained_preview_smoke.mjs "$PACKAGE"
cargo build --bin fmd
for ext in html pdf; do
  SOURCE_DATE_EPOCH=1700000000 "$TARGET_DIR/debug/fmd" "$ART/parity/showcase.md" --no-config --to "$ext" --out "$ART/parity/native.$ext"
  cmp "$ART/parity/native.$ext" "$ART/parity/showcase.wasm.$ext"
done
python3 - "$PACKAGE" <<'PY'
import gzip,json,pathlib,sys
p=pathlib.Path(sys.argv[1]);d=(p/'pkg/franken_markdown_bg.wasm').read_bytes()
assert len(d)<=8_600_000, len(d)  # budget history: scripts/check-wasm-package.sh
assert len(gzip.compress(d,mtime=0))<=3_400_000
for name in json.loads((p/'package.json').read_text())['files']:
    assert (p/name).is_file(), name
print('WASM bytes:',len(d),'gzip:',len(gzip.compress(d,mtime=0)))
PY
printf 'Verified package: %s\n' "$PACKAGE"
