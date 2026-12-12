#!/usr/bin/env bash
set -euo pipefail
# Throwaway fixtures do not belong in the run history.
export RQLENS_RUNS_DB=off

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
# Nor do its helper builds belong in the user's cache.
export RQLENS_CACHE_DIR="$scratch/cache"
# Package verification compiles the unpacked crate. Never let that build replace
# the checkout executable or share its incremental/fingerprint cache.
version=$(awk -F '"' '/^version = / { print $2; exit }' Cargo.toml)
cargo package --locked --allow-dirty --target-dir "$scratch/target"
package_dir="$scratch/target/package/rust-quality-lens-${version}"
cargo build --locked --manifest-path "$package_dir/Cargo.toml" --bin rqlens --target-dir "$scratch/target"

fixture="$scratch/fixture"
mkdir -p "$fixture/src"
cat >"$fixture/Cargo.toml" <<'TOML'
[package]
name = "rqlens-package-smoke"
version = "0.1.0"
edition = "2024"
TOML
cat >"$fixture/src/lib.rs" <<'RS'
/// # Safety
/// `pointer` must be valid for reads.
pub unsafe fn read(pointer: *const i32) -> i32 {
    // SAFETY: the caller guarantees that the pointer is valid.
    unsafe { *pointer }
}
RS
cat >"$fixture/rqlens.toml" <<'TOML'
project_name = "rqlens-package-smoke"
project_root = "."
output_dir = "target/analysis"

[rust]
identity_resolution = "disabled"
TOML

"$scratch/target/debug/rqlens" measure reliability --config "$fixture/rqlens.toml"
test -f "$fixture/target/analysis/lens.db"
"$scratch/target/debug/rqlens" query --config "$fixture/rqlens.toml" \
  "SELECT complete FROM artifact WHERE tool = 'reliability'" | grep -q '"complete": 1'
echo "Packaged rqlens analyzed an external fixture successfully."
