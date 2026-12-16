#!/usr/bin/env bash
# Writes a plugins release's notes and title from dist/plugins.json (scripts/plugins-json.sh), compared
# with the previous release's plugins.json: what's new, updated and unchanged, and for every plugin its
# download, its sha256 and a one-click "Import with Claude" link that pins both.
#
# Usage: scripts/release-notes.sh <previous plugins.json, or "" for none>
#   writes dist/release-notes.md and dist/release-title.txt
#   exit 0: something changed (or there's no previous release); exit 3: every plugin is byte-identical
set -euo pipefail
cd "$(dirname "$0")/.."

prev=${1-}
command -v jq >/dev/null || { echo "release-notes needs jq" >&2; exit 1; }
[ -f dist/plugins.json ] || { echo "no dist/plugins.json: run scripts/plugins-json.sh first" >&2; exit 1; }
[ -n "$prev" ] && [ -f "$prev" ] || prev=""

repo=${GITHUB_REPOSITORY:-bulletxyz/bullet-bot-starter}
server=${GITHUB_SERVER_URL:-https://github.com}

# Each plugin with how it moved since the previous release: new, updated (version), rebuilt (same version,
# new bytes) or unchanged.
jq --slurpfile prev <(if [ -n "$prev" ]; then cat "$prev"; else echo '{"plugins":[]}'; fi) '
  ($prev[0].plugins | map({key: .name, value: .}) | from_entries) as $old
  | .plugins |= map(. + {
      was: ($old[.name].version // null),
      change: (if $old[.name] == null then "new"
               elif $old[.name].version != .version then "updated"
               elif $old[.name].sha256 != .sha256 then "rebuilt"
               else "unchanged" end)})
' dist/plugins.json > dist/plugins-diff.json

if [ -n "$prev" ] && jq -e 'all(.plugins[]; .change == "unchanged")' dist/plugins-diff.json >/dev/null; then
  echo "every plugin matches the previous release" >&2
  exit 3
fi

date=$(date -u +%Y-%m-%d)
jq -r --arg date "$date" --arg first "${prev:+no}" '
  [.plugins[] | select(.change == "new" or .change == "updated") | "\(.name) \(.version)"] as $moved
  | if $first == "" then "Plugins \($date): first release"
    elif ($moved | length) == 0 then "Plugins \($date): rebuilds"
    elif ($moved | length) <= 3 then "Plugins \($date): \($moved | join(", "))"
    else "Plugins \($date): \($moved | length) updated" end
' dist/plugins-diff.json > dist/release-title.txt

jq -r --arg repo "$repo" --arg server "$server" '
  def mib: (. / 1048576 * 100 | floor / 100 | tostring) + " MiB";
  def prompt: "Install the \(.name) \(.kind) plugin v\(.version) from \(.url) with sha256 \(.sha256)";
  def claude: "https://claude.ai/new?q=\(prompt | @uri)";
  def badge: {new: "🆕 new", updated: "⬆️ \(.was) → \(.version)", rebuilt: "🔁 rebuilt",
              unchanged: "unchanged"}[.change];
  def row: "| **\(.name)** | \(.version) | \(badge) | [\(.name).wasm](\(.url)) · \(.bytes | mib) "
    + "| `\(.sha256[0:12])…` | [Import with Claude](\(claude)) |";
  def table($kind):
    [.plugins[] | select(.kind == $kind)] as $rows
    | if ($rows | length) == 0 then [] else
        ["| Plugin | Version | Change | Download | sha256 | Install |",
         "|---|---|---|---|---|---|"] + ($rows | map(row)) end;
  [ "Strategy and signal plugins for [Bullet Bots](https://bullet.xyz/bots), built from "
      + "[`\(.commit[0:7])`](\($server)/\($repo)/commit/\(.commit)).",
    "",
    ( [.plugins[] | select(.change != "unchanged")] as $c
      | if ($c | length) == 0 then "Nothing changed since the previous release."
        else "**Changed:** " + ($c | map("`\(.name)` (\(.change))") | join(", ")) end ),
    "",
    "### Install",
    "Click **Import with Claude** on a plugin, or tell your connected AI agent:",
    "> Install the plugin at `<url>` with sha256 `<sha256>`",
    "",
    "Your wallet approves the exact hash before it runs. Every new plugin starts on paper.",
    "",
    "### Strategies" ] + table("strategy")
  + ["", "### Signals", "Signal plugins feed strategies like `signal-tilt`; install them first."]
  + table("signal")
  + [ "",
      "### Links",
      "- Catalogue: [`plugins.json`](https://\($repo | split("/")[0]).github.io/\($repo | split("/")[1])/plugins.json) "
        + "(this release: [plugins.json](\($server)/\($repo)/releases/download/\(.release)/plugins.json))",
      "- Always the newest build of a plugin: `\($server)/\($repo)/releases/latest/download/<name>.wasm`",
      "- Full hashes: [SHA256SUMS](\($server)/\($repo)/releases/download/\(.release)/SHA256SUMS)",
      "",
      "Backtested and paper results: https://bullet.xyz/bots. Trading is risky; start on paper." ]
  | join("\n")
' dist/plugins-diff.json > dist/release-notes.md

echo "dist/release-notes.md: $(cat dist/release-title.txt)"
