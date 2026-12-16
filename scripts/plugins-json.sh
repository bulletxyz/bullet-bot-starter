#!/usr/bin/env bash
# Writes dist/plugins.json: the catalogue of the plugins in dist/ (scripts/build.sh's output) as a
# release <tag> at <commit> publishes them, each with its download URL, hash, size and description.
#
# Usage: scripts/plugins-json.sh <tag> <commit>   ($GITHUB_REPOSITORY: owner/repo of the release)
set -euo pipefail
cd "$(dirname "$0")/.."

tag=${1:?give the release tag}
commit=${2:?give the commit}
repo=${GITHUB_REPOSITORY:-bulletxyz/bullet-bot-starter}
command -v jq >/dev/null || { echo "plugins-json needs jq" >&2; exit 1; }

sha() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }
field() { sed -n "s/^$1 = \"\(.*\)\"/\1/p" "$2" | head -1; }

entries=()
shopt -s nullglob
for wasm in dist/*.wasm; do
  name=$(basename "$wasm" .wasm)
  if [ -f "strategies/$name/Cargo.toml" ]; then
    kind=strategy manifest="strategies/$name/Cargo.toml"
  elif [ -f "signals/${name//_/-}/Cargo.toml" ]; then
    kind=signal manifest="signals/${name//_/-}/Cargo.toml"
  else
    echo "dist/$name.wasm matches no strategy or signal" >&2
    exit 1
  fi
  entries+=("$(jq -n \
    --arg name "$name" --arg kind "$kind" --arg version "$(field version "$manifest")" \
    --arg url "https://github.com/$repo/releases/download/$tag/$name.wasm" \
    --arg sha256 "$(sha "$wasm")" --argjson bytes "$(wc -c < "$wasm" | tr -d ' ')" \
    --arg description "$(field description "$manifest")" \
    '{name: $name, kind: $kind, version: $version, url: $url, sha256: $sha256, bytes: $bytes,
      description: $description}')")
done
[ ${#entries[@]} -gt 0 ] || { echo "no plugins in dist/: run scripts/build.sh first" >&2; exit 1; }

printf '%s\n' "${entries[@]}" | jq -s \
  --arg commit "$commit" --arg release "$tag" --arg at "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
  '{schema: 1, commit: $commit, release: $release, generatedAt: $at,
    plugins: sort_by(.kind != "strategy", .name)}' > dist/plugins.json
echo "dist/plugins.json: $(jq '.plugins | length' dist/plugins.json) plugins for $tag"
