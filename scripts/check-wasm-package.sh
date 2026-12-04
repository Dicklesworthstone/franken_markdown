#!/usr/bin/env bash
# check-wasm-package.sh — the real proof gate for "first-class WASM" (bead 3i5.6).
#
# Builds the release wasm-bindgen artifact, assembles the browser package, loads
# the GENERATED module in headless node, renders HTML+PDF, asserts byte-identical
# native<->WASM parity over a corpus, and enforces a committed .wasm size budget.
# String-matching source tests do NOT satisfy this gate; only a built, loadable,
# rendering module does.
#
# Requires: rustup wasm32 target, wasm-bindgen CLI (== Cargo.toml version), node.
#
# Usage: scripts/check-wasm-package.sh [run-id]
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"
export RCH_SHIM_LOCAL_IDE=1
export CARGO_TARGET_DIR="${FMD_TARGET_DIR:-$repo_root/target/fmd-checks}"
mkdir -p "$CARGO_TARGET_DIR"
# shellcheck source=scripts/validate-run-id.sh

source scripts/validate-run-id.sh

RUN_ID="${1:-local}"
fmd_validate_run_id "fmd wasm-package" "$RUN_ID"
ART_BASE="$repo_root/tests/artifacts/wasm"
ART="${ART_BASE}/${RUN_ID}"
WORK="$ART/work"
rm -rf -- "$WORK"; mkdir -p -- "$WORK"
LEDGER="$ART/ledger.txt"
: >"$LEDGER"
log() { printf '%s\n' "$*" | tee -a "$LEDGER"; }
log_check() {
  printf 'wasm-package: check id=%s subject=%s outcome=%s\n' "$1" "$2" "$3" | tee -a "$LEDGER"
}

# Committed size budget for the wasm-bindgen .wasm (raw + gzip). The bundled
# fonts and vector-SVG/PDF drawing code dominate; bump consciously (and note why)
# if a real win/cost lands.
#
# History (measured `franken_markdown_bg.wasm` after wasm-bindgen --target web):
#   0.3.0  budget raw 3,200,000→3,300,000  gzip 1,600,000   vector-SVG/PDF
#   0.3.2  measured raw=3,351,808 gzip=1,510,214  budget 3,400,000 / 1,600,000
#   0.3.4  measured raw=3,447,897 gzip=1,557,945  budget 3,500,000 / 1,600,000
#          (~56 KiB Noto Sans Math fallback + JPEG /DCTDecode)
#   0.3.5  measured raw=4,019,715 gzip=1,798,217 brotli=1,344,427
#          budget 4,200,000 / 1,850,000  (smif.2)  +571,818 raw / +240,272 gzip
#          vs 0.3.4. Shipped contributors (not test-only):
#            fmd-math TeX engine + MathML serializer (dominant compiled code);
#            de/fr/nl/es hyphenation tries; CJK UAX #14; variable-font gvar;
#            typography knobs + page numbers; NotoSansMathSymbols regen
#            (bundled TTF 72,908 B, ~+16 KiB vs 0.3.4's +15.4 KiB face).
#          Not trimmed: build-time face subsetting would edit the reserved
#          fmd-font reader. Cost is documented; the gate re-ratchets.
#   0.3.5 (post-math & definition lists)
#          measured raw=4,150,881 gzip=1,848,152 brotli=1,382,581
#          budget 4,300,000 / 1,900,000 (+131,166 raw / +49,935 gzip)
#          Shipped contributors:
#            GFM-plus definition lists AST/parser/HTML/PDF engine,
#            expanded superscript/phonetic glyph fallbacks,
#            MathML block/inline wiring & caret diagnostics.
#   0.4.2 (complete mobile document lab)
#          measured raw=4,493,062 gzip=1,968,860 brotli=1,467,773
#          budget 4,600,000 / 2,050,000 (+342,181 raw / +120,708 gzip)
#          Shipped contributors now reachable from the WASM/mobile ABI:
#            SVG poster + EPUB + self-hosting HTML exporters; semantic AST diff;
#            document intelligence/search/accessibility; transclusion-aware book
#            site ZIP + merged PDF workflows. HTML/PDF parity remains exact.
#   0.5.0 (books, flow engine, native workspace)
#          measured raw=7,701,812 gzip=3,274,774 (python gzip, mtime=0)
#          budget 7,900,000 / 3,400,000 (+3,099,921 raw / +1,273,200 gzip
#          vs the 0.4.5 ratchet). Section deltas vs the 0.4.5 package:
#          code 1,920,768 -> 3,157,608; data 2,793,789 -> 4,536,297.
#          Shipped contributors now reachable from the WASM ABI: reusable
#          book sessions/workers (PDF/EPUB/site, search, inspection, fonts,
#          images), the resumable flow-display engine (shaped reflow, tables,
#          code fences, reader snapshots, case-folded search), the native
#          workspace and document worker, running headers/footers, composed
#          accents and typeset display math. Release v0.5.0 ratchet; parity and
#          smoke gates are unchanged and pass. Trimming is a follow-up.
#
#   0.8.0 (Mermaid diagrams, optical math faces, TTC/OTC, CID CFF1, dialects)
#          measured raw=8,437,739 gzip=3,291,091 (wasm-bindgen 0.2.130)
#          budget 8,600,000 / 3,400,000 (+735,927 raw / +16,317 gzip vs 0.5.0,
#          and -93,649 gzip vs 0.6.0's 3,384,740 gzip).
#          Shipped contributors added across 0.6.0-0.8.0: optical CM math faces,
#          TTC/OTC extraction, CID-keyed CFF1, HVAR/MVAR variable fonts, native
#          Mermaid flowcharts/subgraphs/state/class/ER/timeline compilers,
#          authoring-dialect selection, and Flow EPUB/SVG publishing.
#          Gzip transfer budget (3,400,000) remains unchanged and passes.
#
#   0.10.0 (smart punctuation, ragged right, Gantt and styled Mermaid, search)
#          measured raw=8,667,651 gzip=3,355,626 (python gzip, mtime=0;
#          wasm-bindgen 0.2.130). budget 8,800,000 / 3,400,000
#          (+229,912 raw / +64,535 gzip vs the 0.8.0 ratchet; +330,663 raw vs
#          the 0.9.0 package's 8,336,988, which stayed under 8,600,000 once
#          the embedded workspace scripts were stored once).
#          Shipped contributors added in 0.10.0: Mermaid Gantt schedules and
#          working calendars, flowchart styles and subgraph directions; smart
#          punctuation; the ragged-right breaker; CMYK/YCCK ICC JPEG color;
#          nested SVG viewport and symbol clipping; word-level diffs; the
#          full-content and book search engine; Flow SVG images and portable
#          projects; alignedat, split and multline* math. Embedded scripts
#          grew 32,835 bytes net; the rest is code. No script is stored twice
#          (the other interactive_renderer.js includes are test-only).
#          Gzip transfer budget (3,400,000) remains unchanged and passes.
#
# PREVIOUS_* is the last ratchet's *measured* size (signed delta in the log).
# Update PREVIOUS_* and BUDGET_* together.
PREVIOUS_RAW=8667651
PREVIOUS_GZIP=3355626
BUDGET_RAW=8800000
BUDGET_GZIP=3400000

target="wasm32-unknown-unknown"
package_dir="$CARGO_TARGET_DIR/wasm-package"
pkg_dir="$package_dir/pkg"

require() {
  command -v "$1" >/dev/null 2>&1 || { printf 'fmd wasm-package: missing required tool: %s\n%s\n' "$1" "$2" >&2; exit 3; }
}

if ! rustup target list --installed | grep -qx "$target"; then
  printf "fmd wasm-package: missing Rust target '%s' (rustup target add %s)\n" "$target" "$target" >&2
  exit 3
fi
require wasm-bindgen "Install: cargo install wasm-bindgen-cli --version 0.2.130 --locked"
require node "Install Node.js (>=18)."

log "=== wasm-package gate run=${RUN_ID} ==="
log "core no-default check"
cargo check --no-default-features --lib

log "build release wasm-bindgen adapter (real shippable artifact)"
cargo build --profile wasm-release --target "$target" --no-default-features --features wasm-full --lib

wasm_in="$CARGO_TARGET_DIR/$target/wasm-release/franken_markdown.wasm"
[ -s "$wasm_in" ] || { log "missing wasm artifact: $wasm_in"; exit 1; }

log "wasm-bindgen --target web"
rm -rf "$pkg_dir"; mkdir -p "$pkg_dir"
wasm-bindgen "$wasm_in" --target web --out-dir "$pkg_dir"

# Assemble the package: hand-written wrapper + generated pkg/ + demo.
cp wasm/franken_markdown.js "$package_dir/franken_markdown.js"
cp wasm/franken_markdown.d.ts "$package_dir/franken_markdown.d.ts"
cp wasm/fmd-view.js "$package_dir/fmd-view.js"
cp wasm/fmd-view.d.ts "$package_dir/fmd-view.d.ts"
# Copy every hand-written subpath entry and its runtime dependencies.
for file in interactive.js interactive.d.ts interactive_runtime.mjs interactive_preview.mjs NATIVE_PREVIEW.md INTERACTIVE.md \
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
  document_worker.mjs document_worker_entry.js document-worker.d.ts DOCUMENT_WORKER.md pdf_page.mjs pdf_running.mjs render_typography.mjs; do
  cp "wasm/$file" "$package_dir/$file"
done
cp wasm/package.json "$package_dir/package.json"
cp wasm/README.md "$package_dir/README.md"
mkdir -p "$package_dir/demo"
cp wasm/demo/review.html wasm/demo/revision_review.mjs wasm/demo/REVISION_REVIEW.md "$package_dir/demo/"
cp wasm/demo/document_lab.mjs "$package_dir/demo/"
cp wasm/demo/index.html "$package_dir/demo/index.html"
cp wasm/demo/demo.js "$package_dir/demo/demo.js"
cp wasm/demo/demo_workspace_runtime.mjs wasm/demo/demo_workspace_worker.mjs wasm/demo/demo_workspace_worker_entry.js "$package_dir/demo/"
cp wasm/demo/demo_file_controls.mjs "$package_dir/demo/"
cp wasm/demo/web-component.html "$package_dir/demo/web-component.html"
cp wasm/demo/sample.md "$package_dir/demo/sample.md"
cp wasm/demo/flow-canvas.html wasm/demo/flow-canvas.js wasm/demo/flow_canvas_navigation.mjs wasm/demo/external_link.mjs wasm/demo/flow_preview_controller.mjs wasm/demo/local_image_sources.mjs wasm/demo/flow_reading_controls.mjs wasm/demo/flow_preview_export.mjs wasm/demo/flow_export_controls.mjs wasm/demo/flow_pdf_verification_controls.mjs "$package_dir/demo/"
for file in book.html book.js book_pdf_controls.mjs book_collection.mjs book_font_assets.mjs book_font_authoring.mjs book_font_controls.mjs book_image_controls.mjs book_controls.mjs book_edition.mjs book_zip.mjs book_edition_controls.mjs book_library_store.mjs book_library_session.mjs book_library_controls.mjs book_preview_controls.mjs book_search_controls.mjs book_reader_search_controls.mjs book_source_search.mjs book_source_rename.mjs book_source_history.mjs book_source_formatting.mjs book_file_session.mjs book_file_controls.mjs book_directory_session.mjs book_source_merge.mjs book_directory_controls.mjs book_source_archive.mjs book_source_archive_controls.mjs book_source_folder.mjs book_source_folder_controls.mjs book_inspection_controls.mjs flow-source.js source_commands.mjs source_formatting.mjs SOURCE_FORMATTING.md flow_document.mjs flow_file_session.mjs flow_file_controls.mjs flow_render_settings.mjs flow_project.mjs flow_project_controls.mjs flow_image_state.mjs flow_portable_project.mjs FLOW_PORTABLE_PROJECT.md flow_draft_store.mjs flow_draft_session.mjs flow_draft_controls.mjs; do
  cp "wasm/demo/$file" "$package_dir/demo/$file"
done

for artifact in \
  "$package_dir/franken_markdown.js" "$package_dir/franken_markdown.d.ts" \
  "$package_dir/fmd-view.js" "$package_dir/fmd-view.d.ts" \
  "$package_dir/package.json" "$package_dir/demo/index.html" "$package_dir/demo/demo.js" \
  "$pkg_dir/franken_markdown.js" "$pkg_dir/franken_markdown_bg.wasm"; do
  [ -s "$artifact" ] || { log "expected package artifact missing: $artifact"; exit 1; }
done
log "package assembled at $package_dir"

# Manifest completeness (publishability proof, npm-free): every path declared in
# package.json files[] must exist in the assembled package — exactly what
# `npm pack` would include. Plus the README npm auto-ships. The only remaining
# step to publish is a maintainer pushing a tag (see .github/workflows/release-wasm.yml).
log "manifest completeness (publishability):"
manifest_fail=0
# Capture the declared file list first (a command substitution, so `set -e`
# catches a python failure — a process substitution would not, and an empty list
# would vacuously "pass").
declared_files="$(python3 -c "import json; [print(f) for f in json.load(open('wasm/package.json'))['files']]")"
[ -n "$declared_files" ] || { log "manifest FAIL: could not read package.json files[]"; exit 1; }
while IFS= read -r rel; do
  [ -n "$rel" ] || continue
  if [ -s "$package_dir/$rel" ]; then
    log "  files[] ${rel}: present"
  else
    log "  files[] ${rel}: MISSING"; manifest_fail=1
  fi
done <<<"$declared_files"
if [ -s "$package_dir/README.md" ]; then log "  README.md: present"; else log "  README.md: MISSING"; manifest_fail=1; fi
[ "$manifest_fail" -eq 0 ] || { log "manifest FAIL: declared package files missing from assembly"; exit 1; }

# Size budget (raw + gzip; brotli where available), with a ratchet, plus a
# checksum so the artifact identity is recorded in the ledger.
bg="$pkg_dir/franken_markdown_bg.wasm"
raw=$(wc -c <"$bg"); gz=$(gzip -c "$bg" | wc -c)
raw=${raw// /}
gz=${gz// /}
if command -v brotli >/dev/null 2>&1; then br=$(brotli -c "$bg" | wc -c); br=${br// /}; else br="n/a"; fi
fmt_delta() {
  local d="$1"
  if [ "$d" -gt 0 ]; then printf '+%s' "$d"
  elif [ "$d" -eq 0 ]; then printf '0'
  else printf '%s' "$d"
  fi
}
delta_raw=$(fmt_delta $((raw - PREVIOUS_RAW)))
delta_gz=$(fmt_delta $((gz - PREVIOUS_GZIP)))
log "wasm size: raw=${raw} (budget ${BUDGET_RAW}, delta vs last ratchet ${delta_raw}); gzip=${gz} (budget ${BUDGET_GZIP}, delta vs last ratchet ${delta_gz}); brotli=${br}"
log "wasm sha256: $(sha256sum "$bg" | cut -d' ' -f1)"
size_fail=0
if [ "$raw" -le "$BUDGET_RAW" ]; then
  log_check "smif.2.size.raw" "raw=${raw} budget=${BUDGET_RAW} delta=${delta_raw}" PASS
else
  log_check "smif.2.size.raw" "raw=${raw} budget=${BUDGET_RAW} delta=${delta_raw}" FAIL
  log "SIZE FAIL: raw ${raw} > ${BUDGET_RAW}"
  size_fail=1
fi
if [ "$gz" -le "$BUDGET_GZIP" ]; then
  log_check "smif.2.size.gzip" "gzip=${gz} budget=${BUDGET_GZIP} delta=${delta_gz}" PASS
else
  log_check "smif.2.size.gzip" "gzip=${gz} budget=${BUDGET_GZIP} delta=${delta_gz}" FAIL
  log "SIZE FAIL: gzip ${gz} > ${BUDGET_GZIP}"
  size_fail=1
fi

# Native binary for the parity oracle (debug is fine: output is deterministic).
log "build native fmd (parity oracle)"
host_target="$(rustc -vV | sed -n 's|host: ||p')"
# The build must not abort under `set -e` before the host-executable check can
# engage: an rch offload can fail outright (no same-OS worker for a darwin
# target) or copy back a wrong-OS binary. Both paths fall through to the
# local-bypass rebuild below.
if ! cargo build --quiet --bin fmd --target "$host_target"; then
  log "remote-routed fmd build failed; building the parity oracle locally"
  RCH_CARGO_WRAPPER_BYPASS=1 cargo build --quiet --bin fmd --target "$host_target"
fi
fmd="$CARGO_TARGET_DIR/$host_target/debug/fmd"
if [ ! -x "$fmd" ] && [ -x "$CARGO_TARGET_DIR/debug/fmd" ]; then
  fmd="$CARGO_TARGET_DIR/debug/fmd"
fi
if [ ! -x "$fmd" ] || ! "$fmd" --version >/dev/null 2>&1; then
  log "fmd binary not executable on host; rebuilding locally"
  RCH_CARGO_WRAPPER_BYPASS=1 cargo build --quiet --bin fmd --target "$host_target"
  fmd="$CARGO_TARGET_DIR/$host_target/debug/fmd"
  if [ ! -x "$fmd" ] && [ -x "$CARGO_TARGET_DIR/debug/fmd" ]; then
    fmd="$CARGO_TARGET_DIR/debug/fmd"
  fi
fi


# Corpus: the showcase plus a focused probe.
EPOCH=1700000000
corpus=()
cp examples/showcase.md "$WORK/showcase.md"; corpus+=("$WORK/showcase.md")
# shellcheck disable=SC2016 # The Markdown code fence is intentional literal fixture text.
printf '# Probe\n\n> quote\n>\n> more\n\nBody with a [link](https://example.com) and `code`.\n\n| A | B |\n|---|--:|\n| 1 | 2 |\n| 3 | 4 |\n\n```rust\nfn x() {}\n```\n\n---\n' >"$WORK/probe.md"
corpus+=("$WORK/probe.md")

# WASM side: load the generated module and render the corpus.
log "headless node: load generated module + render corpus"
node wasm/smoke.mjs "$package_dir" "$bg" "$WORK" "$EPOCH" "${corpus[@]}" 2>&1 | tee -a "$LEDGER"

log "headless node: persistent editor sessions against generated WASM"
node wasm/flow_smoke.mjs "$package_dir" "$bg" 2>&1 | tee -a "$LEDGER"

log "headless node: production worker entry against generated WASM"
node wasm/flow_worker_smoke.mjs "$package_dir" "$bg" 2>&1 | tee -a "$LEDGER"

log "headless node: actual glyph-outline batches against generated WASM"
node wasm/flow_outlines_smoke.mjs "$package_dir" "$bg" 2>&1 | tee -a "$LEDGER"

log "headless node: revision-fenced HTML/PDF exports against generated WASM"
node wasm/flow_export_smoke.mjs "$package_dir" "$bg" 2>&1 | tee -a "$LEDGER"
node wasm/book_source_updates_smoke.mjs "$package_dir" 2>&1 | tee -a "$LEDGER"
node wasm/site_publication_smoke.mjs "$package_dir" 2>&1 | tee -a "$LEDGER"
node wasm/book_retained_preview_smoke.mjs "$package_dir" 2>&1 | tee -a "$LEDGER"

log "headless node: cancellable document workers and demo lifecycle"
node --test wasm/native_pdf_proof.test.mjs wasm/native_pdf_proof_package.test.mjs 2>&1 | tee -a "$LEDGER"
node --test wasm/tests/book_font_authoring.test.mjs wasm/tests/book_font_controls.test.mjs wasm/tests/book_font_package.test.mjs 2>&1 | tee -a "$LEDGER"
node --test wasm/tests/book_image_*.test.mjs 2>&1 | tee -a "$LEDGER"
node --test wasm/tests/book_pdf*.test.mjs 2>&1 | tee -a "$LEDGER"
node --test wasm/tests/book_retained_exports.test.mjs wasm/tests/book_publishing_retention.test.mjs 2>&1 | tee -a "$LEDGER"
node --test wasm/tests/book_portable*.test.mjs 2>&1 | tee -a "$LEDGER"
node --test wasm/tests/book_source_history*.test.mjs 2>&1 | tee -a "$LEDGER"
node --test wasm/tests/book_source_rename*.test.mjs 2>&1 | tee -a "$LEDGER"
node --test wasm/tests/book_search_index.test.mjs wasm/tests/book_search_worker.test.mjs wasm/tests/book_reader_search_controls.test.mjs wasm/tests/book_preview_controls.test.mjs 2>&1 | tee -a "$LEDGER"
node --test wasm/tests/book_source_diagnostics.test.mjs 2>&1 | tee -a "$LEDGER"
node --test wasm/tests/book_render_diagnostics.test.mjs 2>&1 | tee -a "$LEDGER"
node --test wasm/tests/book_publication*.test.mjs 2>&1 | tee -a "$LEDGER"
node --test wasm/tests/book_edition*.test.mjs 2>&1 | tee -a "$LEDGER"
node --test wasm/tests/book_file_*.test.mjs 2>&1 | tee -a "$LEDGER"
node --test wasm/tests/book_directory_*.test.mjs 2>&1 | tee -a "$LEDGER"
node --test wasm/tests/book_source_archive*.test.mjs 2>&1 | tee -a "$LEDGER"
node --test wasm/tests/book_source_folder*.test.mjs 2>&1 | tee -a "$LEDGER"
node --test wasm/document_batch*.test.mjs 2>&1 | tee -a "$LEDGER"
node --test wasm/document_comparison.test.mjs wasm/document_worker.test.mjs wasm/demo_worker.test.mjs wasm/pdf_page.test.mjs wasm/pdf_page_abi.test.mjs 2>&1 | tee -a "$LEDGER"
node --experimental-vm-modules --test --test-concurrency=1 wasm/search_index_api.test.mjs wasm/document_search.test.mjs 2>&1 | tee -a "$LEDGER"
node wasm/analysis_profile_smoke.mjs "$package_dir" "$bg" 2>&1 | tee -a "$LEDGER"
node --test --test-concurrency=1 wasm/tests/demo_workspace*.test.mjs 2>&1 | tee -a "$LEDGER"
node --test --test-concurrency=1 wasm/tests/demo_file_*.test.mjs 2>&1 | tee -a "$LEDGER"
node --test wasm/tests/flow_project*.test.mjs wasm/tests/flow_source_entry.test.mjs wasm/tests/flow_source_package.test.mjs wasm/tests/flow_demo_package.test.mjs 2>&1 | tee -a "$LEDGER"
node wasm/document_worker_smoke.mjs "$package_dir" "$bg" 2>&1 | tee -a "$LEDGER"
node --test wasm/document_inspector*.test.mjs 2>&1 | tee -a "$LEDGER"
node wasm/document_inspector_smoke.mjs "$package_dir" "$bg" 2>&1 | tee -a "$LEDGER"
node --test wasm/native_source_project*.test.mjs wasm/native_recovery*.test.mjs 2>&1 | tee -a "$LEDGER"
node wasm/native_source_project_smoke.mjs "$package_dir" "$bg" 2>&1 | tee -a "$LEDGER"

# Native side + byte parity.
log "native<->WASM byte parity:"
parity_fail=0
for md in "${corpus[@]}"; do
  stem="$(basename "$md" .md)"
  "$fmd" "$md" --out "$WORK/${stem}.native.html" >/dev/null 2>&1
  SOURCE_DATE_EPOCH="$EPOCH" "$fmd" "$md" --to pdf --out "$WORK/${stem}.native.pdf" >/dev/null 2>&1
  for ext in html pdf; do
    if cmp -s "$WORK/${stem}.wasm.${ext}" "$WORK/${stem}.native.${ext}"; then
      log "  ${stem}.${ext}: IDENTICAL ($(wc -c <"$WORK/${stem}.native.${ext}") bytes, sha256 $(sha256sum "$WORK/${stem}.wasm.${ext}" | cut -c1-16))"
    else
      log "  ${stem}.${ext}: DIFFER — wasm and native render diverged"; parity_fail=1
    fi
  done
done

log ""
if [ "$size_fail" -eq 0 ] && [ "$parity_fail" -eq 0 ]; then
  log "wasm-package gate: ok — generated module loads, renders, matches native byte-for-byte, within size budget."
  exit 0
fi
log "wasm-package gate: FAILED (size_fail=${size_fail} parity_fail=${parity_fail})."
exit 1
