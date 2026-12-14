#!/usr/bin/env bash
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
cli="$(cd "$here/.." && pwd)"
binary="${1:-$cli/target/release/paid}"
[ -x "$binary" ] || { echo "Build the CLI first: cargo build --release" >&2; exit 1; }
work="$(mktemp -d)"
server=""
cleanup() {
  if [ -n "$server" ]; then kill "$server" 2>/dev/null || true; fi
  rm -rf "$work"
}
trap cleanup EXIT

case "$(uname -s)-$(uname -m)" in
  Darwin-arm64) key=darwin-arm64 ;;
  Darwin-x86_64) key=darwin-x64 ;;
  Linux-x86_64) key=linux-x64 ;;
  Linux-aarch64 | Linux-arm64) key=linux-arm64 ;;
  *) echo "No installer test for $(uname -s) $(uname -m)" >&2; exit 1 ;;
esac
target="$(node -e '
  const p = require(process.argv[1]).find((p) => p.key === process.argv[2]);
  console.log(p.target);
' "$here/../npm/cli/platforms.json" "$key")"
# shellcheck disable=SC2034
version="$("$binary" --version)"

mkdir -p "$work/artifacts/$target"
cp "$binary" "$work/artifacts/$target/paid"
"$cli/npm/release-assets.sh" "$work/artifacts" "$work/release" >/dev/null

node -e '
  const http = require("node:http"), fs = require("node:fs"), path = require("node:path");
  const root = process.argv[1];
  const server = http.createServer((req, res) => {
    const file = path.join(root, path.basename(new URL(req.url, "http://x").pathname));
    fs.readFile(file, (error, data) => {
      if (error) { res.writeHead(404); res.end("not found"); return; }
      res.writeHead(200); res.end(data);
    });
  });
  server.listen(0, "127.0.0.1", () => console.log(server.address().port));
' "$work/release" >"$work/port" &
server=$!
disown "$server"
for _ in $(seq 1 50); do [ -s "$work/port" ] && break; sleep 0.1; done
base="http://127.0.0.1:$(cat "$work/port")"

failures=0
check() {
  if eval "$2"; then
    echo "ok: $1"
  else
    echo "FAIL: $1"
    failures=$((failures + 1))
  fi
}

install() {
  local home="$1"
  shift
  env -i PATH="${STUB_PATH:+$STUB_PATH:}/usr/bin:/bin:/usr/sbin:/sbin:$(dirname "$(command -v node)")" \
    HOME="$home" SHELL=/bin/zsh PAID_DOWNLOAD_BASE="$base" "$@" \
    sh <"$here/install.sh" >"$home.out" 2>&1
}

home="$work/home"
mkdir -p "$home"
check "installs this machine's build" 'install "$home"'
check "the installed CLI runs and is this version" '[ "$("$home/.paid/bin/paid" --version)" = "$version" ]'
check "adds it to PATH in the shell profile" 'grep -Fq "$home/.paid/bin" "$home/.zshrc"'
install "$home" || true
check "a second run adds it only once" '[ "$(grep -Fc "$home/.paid/bin" "$home/.zshrc")" = 1 ]'

home="$work/home-no-path"
mkdir -p "$home"
check "PAID_NO_MODIFY_PATH leaves the profile alone" \
  'install "$home" PAID_NO_MODIFY_PATH=1 && [ ! -e "$home/.zshrc" ]'

home="$work/home-dir"
mkdir -p "$home"
check "PAID_INSTALL_DIR picks the folder" \
  'install "$home" PAID_INSTALL_DIR="$home/bin" PAID_NO_MODIFY_PATH=1 && [ -x "$home/bin/paid" ]'

home="$work/home-odd"
mkdir -p "$home"
# shellcheck disable=SC2034
odd="$home/it's \$HOME \`x\` \"q\"/bin"
check "PATH line keeps a folder name with \$, quotes and backticks as it is" \
  'install "$home" PAID_INSTALL_DIR="$odd" && [ -x "$odd/paid" ] &&
   [ "$(env -i PATH=/usr/bin:/bin sh -c ". \"\$1\" && printf %s \"\${PATH%%:*}\"" sh "$home/.zshrc")" = "$odd" ]'
install "$home" PAID_INSTALL_DIR="$odd" || true
check "and a second run adds that line only once" '[ "$(grep -c "^export PATH=" "$home/.zshrc")" = 1 ]'

cp -R "$work/release" "$work/release-good"
printf 'x' >>"$work/release/paid-$key.tar.gz"
home="$work/home-tampered"
mkdir -p "$home"
check "refuses a download that doesn't match SHA256SUMS" '! install "$home"'
check "says why, and installs nothing" \
  'grep -q "Nothing was installed" "$home.out" && [ ! -e "$home/.paid/bin/paid" ]'
rm -rf "$work/release" && mv "$work/release-good" "$work/release"

mkdir -p "$work/stub"
printf '#!/bin/sh\ncase "$1" in -s) echo SunOS ;; *) echo sparc ;; esac\n' >"$work/stub/uname"
chmod +x "$work/stub/uname"
home="$work/home-sunos"
mkdir -p "$home"
check "refuses a platform with no build" '! STUB_PATH="$work/stub" install "$home"'
check "and names the platforms it supports" 'grep -q "It runs on macOS, Linux and Windows" "$home.out"'

if [ "$failures" -gt 0 ]; then
  echo "$failures check(s) failed. Output of the last run:"
  cat "$home.out"
  exit 1
fi
echo "install.sh works"
