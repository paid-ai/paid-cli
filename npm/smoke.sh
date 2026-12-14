#!/usr/bin/env bash
set -euo pipefail

target="$1"
artifacts="$(cd "$2" && pwd)"
version="$3"
here="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

node "$here/prepare.mjs" --version "$version" --artifacts "$artifacts" --out "$work/packages" --only "$target"
mkdir -p "$work/packs" "$work/project"
for package in "$work"/packages/*; do
  (cd "$package" && npm pack --silent --pack-destination "$work/packs" >/dev/null)
done

cd "$work/project"
npm init -y >/dev/null
npm install --silent --no-audit --no-fund "$work"/packs/*.tgz
paid="$work/project/node_modules/.bin/paid"

expect() {
  local label="$1" pattern="$2"
  shift 2
  local output
  if ! output="$("$@" 2>&1)" || ! grep -q -- "$pattern" <<<"$output"; then
    echo "FAIL: $label (expected \"$pattern\")"
    echo "$output" | head -20
    exit 1
  fi
  echo "ok: $label"
}

expect "reports the release version" "^$version\$" "$paid" --version
expect "lists the /v1 commands" "Resources:" "$paid" --help
expect "finds a legacy command" "list" "$paid" legacy customer --help
expect "runs a command" "No active Paid environment profile" env PAID_CONFIG="$work/none.json" "$paid" profile

case "$target" in
  *windows*) echo "ok: Windows runs the Node launcher" ;;
  *)
    launcher="$work/project/node_modules/@paid-ai/cli/bin/paid"
    if head -c 2 "$launcher" | grep -q '#!'; then
      echo "FAIL: postinstall left the Node launcher in place of the binary"
      exit 1
    fi
    echo "ok: bin/paid is the native binary"
    ;;
esac
