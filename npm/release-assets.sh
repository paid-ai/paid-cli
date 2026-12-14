#!/usr/bin/env bash
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
artifacts="$(cd "$1" && pwd)"
mkdir -p "$2"
out="$(cd "$2" && pwd)"

node -e '
  for (const p of require(process.argv[1])) console.log(`${p.key} ${p.target} ${p.binary}`);
' "$here/cli/platforms.json" | while read -r key target binary; do
  source="$artifacts/$target/$binary"
  [ -f "$source" ] || continue
  if [ "$binary" = paid.exe ]; then
    (cd "$artifacts/$target" && zip -q -X "$out/paid-$key.zip" paid.exe)
  else
    tar -czf "$out/paid-$key.tar.gz" -C "$artifacts/$target" paid
  fi
done

cd "$out"
assets=(paid-*.tar.gz paid-*.zip)
existing=()
for asset in "${assets[@]}"; do
  [ -f "$asset" ] && existing+=("$asset")
done
[ "${#existing[@]}" -gt 0 ] || { echo "No binaries found in $artifacts" >&2; exit 1; }
if command -v sha256sum >/dev/null 2>&1; then
  sha256sum "${existing[@]}" >SHA256SUMS
else
  shasum -a 256 "${existing[@]}" >SHA256SUMS
fi
cat SHA256SUMS
