#!/usr/bin/env bash
# Builds every plugin in strategies/ and signals/ into a WASM component (wasm32-wasip2, release)
# and puts it in dist/ as <name>.wasm, with <name>.wasm.sha256 and dist/SHA256SUMS. A strategy's
# name is its folder's; a signal's is its folder's with `-` as `_` (a signal name is a-z, 0-9 and
# `_`): what the bot shows and what the owner signs.
#
# Usage: scripts/build.sh [--signal] [name ...] (no names: every strategy and signal plugin)
set -euo pipefail
cd "$(dirname "$0")/.."

export LC_ALL=C
target=wasm32-wasip2
sysroot=$(rustc --print sysroot)
if [ ! -d "$sysroot/lib/rustlib/$target" ]; then
  echo "The $target target is missing. Install it with: rustup target add $target" >&2
  exit 1
fi

# kind:folder of each plugin. Only crates with a cdylib are plugins; the rest are built-ins.
plugins=()
if [[ ${1:-} == --signal ]]; then
  shift
  [ "$#" -gt 0 ] || { echo "Give the signal's name." >&2; exit 1; }
  for name in "$@"; do
    folder=$name
    [ -d "signals/$folder" ] || folder=${name//_/-}
    plugins+=("signal:$folder")
  done
elif [ $# -gt 0 ]; then
  for name in "$@"; do plugins+=("strategy:$name"); done
else
  for d in strategies/*/; do grep -q cdylib "$d/Cargo.toml" && plugins+=("strategy:$(basename "$d")"); done
  for d in signals/*/; do grep -q cdylib "$d/Cargo.toml" && plugins+=("signal:$(basename "$d")"); done
fi

sha() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }
field() {
  local v
  v=$(sed -n "s/^$1 = \"\(.*\)\"/\1/p" "$2" | head -1)
  [ -n "$v" ] || { echo "$2 has no $1 = \"...\" line" >&2; exit 1; }
  echo "$v"
}

dir_of() { if [[ $1 == signal ]]; then echo signals; else echo strategies; fi; }
name_of() { if [[ $1 == signal ]]; then echo "${2//-/_}"; else echo "$2"; fi; }

packages=()
for plugin in "${plugins[@]}"; do
  kind=${plugin%%:*} folder=${plugin#*:}
  manifest="$(dir_of "$kind")/$folder/Cargo.toml"
  [ -f "$manifest" ] || { echo "no $kind named $folder ($manifest)" >&2; exit 1; }
  grep -q cdylib "$manifest" || { echo "$folder is a built-in, not a plugin" >&2; exit 1; }
  packages+=(-p "$(field name "$manifest")")
done

# No local paths inside the file, so the same source and toolchain give the same bytes in any
# folder. CARGO_ENCODED_RUSTFLAGS (flags split by 0x1f) keeps a path with spaces whole.
cargo_home=${CARGO_HOME:-$HOME/.cargo}
sep=$(printf '\037')
flags="--remap-path-prefix=$PWD=/starter${sep}--remap-path-prefix=$cargo_home=/cargo"
if [ -n "${RUSTFLAGS:-}" ]; then flags="$(echo "$RUSTFLAGS" | tr ' ' "$sep")${sep}$flags"; fi
export CARGO_ENCODED_RUSTFLAGS="$flags"
unset RUSTFLAGS
cargo build --locked --release --target "$target" "${packages[@]}"

mkdir -p dist
# Written again once every plugin passed, so a refused build leaves none that is wrong.
rm -f dist/SHA256SUMS
printf '\n%-20s %-9s %s\n' name version sha256
for plugin in "${plugins[@]}"; do
  kind=${plugin%%:*} folder=${plugin#*:}
  name=$(name_of "$kind" "$folder")
  manifest="$(dir_of "$kind")/$folder/Cargo.toml"
  crate=$(field name "$manifest" | tr - _)
  version=$(field version "$manifest")
  cp "${CARGO_TARGET_DIR:-target}/$target/release/$crate.wasm" "dist/$name.wasm"
  if [[ $kind == signal ]]; then
    label=$(printf 'bb-signal-meta{"name":"%s","version":"%s",' "$name" "$version")
  else
    label="bb-strategy-meta$name|$version"
  fi
  if ! tr '\n' '|' < "dist/$name.wasm" | grep -a -F "$label" >/dev/null; then
    echo "dist/$name.wasm is not labelled $name $version:" \
      "use the plugin's name and the Cargo.toml version in the plugin descriptor" >&2
    rm -f "dist/$name.wasm" "dist/$name.wasm.sha256"
    exit 1
  fi
  hash=$(sha "dist/$name.wasm")
  echo "$hash  $name.wasm" > "dist/$name.wasm.sha256"
  printf '%-20s %-9s %s\n' "$name" "$version" "$hash"
done
cat dist/*.wasm.sha256 > dist/SHA256SUMS
echo
echo "Install it on your bot: docs/INSTALL.md"
