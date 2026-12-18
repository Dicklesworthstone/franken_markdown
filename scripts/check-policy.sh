#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"
export CARGO_TARGET_DIR="${FMD_TARGET_DIR:-$repo_root/target/fmd-checks}"

fail() {
  printf 'fmd policy check: %s\n' "$*" >&2
  exit 1
}

root_name="$(cargo metadata --no-deps --format-version 1 \
  | tr -d '\n' \
  | sed -n 's/.*"packages":\[{"name":"\([^"]*\)".*/\1/p')"

if [ "$root_name" != "franken_markdown" ]; then
  fail "unexpected root package '$root_name' (expected franken_markdown)"
fi

echo "fmd policy check: no-default core dependency graph"
# Since the fm-ydw workspace conversion, `cargo tree` at the root prints one
# tree per default member (root, fmd-font, fmd-math), so the old "exactly one
# line" assertion is wrong in shape while the intent stands: the core graph may
# contain FIRST-PARTY workspace crates only — any third-party package is a
# policy failure.
first_party='^(franken_markdown|fmd-font|fmd-math) v'
core_tree="$(cargo tree --no-default-features --prefix none --edges normal)"
core_offenders="$(printf '%s\n' "$core_tree" \
  | sed -e '/^[[:space:]]*$/d' -e 's/ (\*)$//' \
  | grep -Ev "$first_party" || true)"
if [ -n "$core_offenders" ]; then
  printf '%s\n' "$core_tree" >&2
  fail "the --no-default-features core must have zero third-party normal dependencies (offending: $(printf '%s' "$core_offenders" | tr '\n' ' '))"
fi

case "$core_tree" in
  *franken_markdown\ v*) ;;
  *)
    printf '%s\n' "$core_tree" >&2
    fail "the --no-default-features cargo tree must include the franken_markdown root"
    ;;
esac

echo "fmd policy check: banned dependency forest scan"
all_feature_crates="$(cargo tree --all-features --prefix none --edges normal \
  | awk '{print $1}' \
  | sort -u)"

banned=(
  blitz
  chromiumoxide
  comrak
  cosmic-text
  fantoccini
  fontconfig
  fontconfig-sys
  headless_chrome
  ironpress
  krilla
  onig
  onig_sys
  pulldown-cmark
  reqwest
  syntect
  thirtyfour
  tokio
  typst
  yeslogic-fontconfig-sys
)

for crate in "${banned[@]}"; do
  if printf '%s\n' "$all_feature_crates" | grep -Fxq "$crate"; then
    fail "banned crate '$crate' is present in the all-features dependency graph"
  fi
done

echo "fmd policy check: batch/asupersync isolation (native-only, opt-in)"
# The render core, the default build, and every wasm/no-default build must never
# pull the batch orchestration framework (asupersync); it is opt-in via
# --features batch only (bead zmd.1.6). The --no-default-features core was
# already asserted to have zero third-party deps above, so it cannot contain it.
default_crates="$(cargo tree --prefix none --edges normal | awk '{print $1}' | sort -u)"
if printf '%s\n' "$default_crates" | grep -Fxq asupersync; then
  fail "asupersync must not be in the default dependency graph (opt-in via --features batch)"
fi
# `2>/dev/null` hides asupersync's benign "unclosed table" fixture warning; wrap
# the assignment in `if !` so a genuine resolve/fetch failure reports a clear
# error instead of a silent `set -e` abort.
if ! batch_crates="$(cargo tree --features batch --prefix none --edges normal 2>/dev/null \
  | awk '{print $1}' | sort -u)"; then
  fail "cargo tree --features batch failed — could not resolve the batch (asupersync) dependency graph"
fi
if ! printf '%s\n' "$batch_crates" | grep -Fxq asupersync; then
  fail "the --features batch graph must include asupersync (feature wiring broken)"
fi
asupersync_lines="$(cargo tree --features batch --prefix none --edges normal 2>/dev/null \
  | grep -E '^asupersync v' | sed 's/ (\*)$//' | sort -u)"
asupersync_count="$(printf '%s\n' "$asupersync_lines" | sed '/^[[:space:]]*$/d' | wc -l | tr -d ' ')"
if [ "$asupersync_count" -ne 1 ]; then
  printf '%s\n' "$asupersync_lines" >&2
  fail "expected exactly 1 unified asupersync package line under --features batch, found $asupersync_count"
fi

echo "fmd policy check: no native build script"
for crate_dir in . fmd-font fmd-math; do
  if [ -e "$crate_dir/build.rs" ]; then
    fail "$crate_dir/build.rs is not allowed without an explicit architecture decision"
  fi
done

echo "fmd policy check: unsafe policy is enforced by Rust lints"
grep -q 'unsafe_code = "forbid"' Cargo.toml \
  || fail 'Cargo.toml must keep [lints.rust] unsafe_code = "forbid"'
grep -q '#!\[forbid(unsafe_code)\]' src/lib.rs \
  || fail 'src/lib.rs must keep #![forbid(unsafe_code)]'
for member in fmd-font fmd-math; do
  [ -d "$member" ] || continue
  grep -q 'unsafe_code = "forbid"' "$member/Cargo.toml" \
    || fail "$member/Cargo.toml must keep [lints.rust] unsafe_code = \"forbid\""
done

cargo check --no-default-features --lib >/dev/null

echo "fmd policy check: ok"
