#!/bin/sh
set -eu

repository="https://github.com/paid-ai/paid-cli"

say() {
  printf '%s\n' "$*"
}

fail() {
  printf 'paid install: %s\n' "$*" >&2
  exit 1
}

platform() {
  os="$(uname -s)"
  arch="$(uname -m)"
  case "$os" in
    Darwin) os=darwin ;;
    Linux) os=linux ;;
    MINGW* | MSYS* | CYGWIN*)
      fail "on Windows, install from PowerShell: irm https://cli.paid.ai/install.ps1 | iex"
      ;;
    *) fail "there's no Paid CLI build for $os. It runs on macOS, Linux and Windows." ;;
  esac
  case "$arch" in
    arm64 | aarch64) arch=arm64 ;;
    x86_64 | amd64) arch=x64 ;;
    *) fail "there's no Paid CLI build for $os on $arch. It runs on x64 and arm64." ;;
  esac
  if [ "$os" = darwin ] && [ "$arch" = x64 ] &&
    [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || true)" = 1 ]; then
    arch=arm64
  fi
  printf '%s-%s' "$os" "$arch"
}

download() {
  if command -v curl >/dev/null 2>&1; then
    curl --fail --silent --show-error --location --retry 3 --output "$2" "$1"
  elif command -v wget >/dev/null 2>&1; then
    wget --quiet --output-document="$2" "$1"
  else
    fail "it needs curl or wget to download the CLI."
  fi
}

sha256() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | cut -d ' ' -f 1
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | cut -d ' ' -f 1
  elif command -v openssl >/dev/null 2>&1; then
    openssl dgst -sha256 "$1" | sed 's/^.*= //'
  else
    fail "it needs sha256sum, shasum or openssl to check the download."
  fi
}

quote_sh() {
  printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")"
}
quote_fish() {
  printf "'%s'" "$(printf '%s' "$1" | sed -e 's/\\/\\\\/g' -e "s/'/\\\\'/g")"
}

add_to_path() {
  dir="$1"
  shell_name="$(basename "${SHELL:-sh}")"
  line="export PATH=$(quote_sh "$dir"):\"\$PATH\""
  case "$shell_name" in
    zsh) profile="${ZDOTDIR:-$HOME}/.zshrc" ;;
    bash)
      if [ "$(uname -s)" = Darwin ]; then
        profile="$HOME/.bash_profile"
      else
        profile="$HOME/.bashrc"
      fi
      ;;
    fish)
      profile="${XDG_CONFIG_HOME:-$HOME/.config}/fish/config.fish"
      line="fish_add_path $(quote_fish "$dir")"
      ;;
    *) profile="$HOME/.profile" ;;
  esac
  if [ -f "$profile" ] && { grep -Fqx -- "$line" "$profile" || grep -Fq -- "$dir" "$profile"; }; then
    return 0
  fi
  mkdir -p "$(dirname "$profile")"
  printf '\n# Paid CLI\n%s\n' "$line" >>"$profile"
  say "Added $dir to your PATH in $profile."
  say "To use paid in this shell now, run: $line"
}

main() {
  key="$(platform)"
  asset="paid-$key.tar.gz"
  version="${PAID_VERSION:-}"
  version="${version#v}"
  if [ -n "${PAID_DOWNLOAD_BASE:-}" ]; then
    base="$PAID_DOWNLOAD_BASE"
  elif [ -n "$version" ]; then
    base="$repository/releases/download/v$version"
  else
    base="$repository/releases/latest/download"
  fi
  install_dir="${PAID_INSTALL_DIR:-$HOME/.paid/bin}"

  work="$(mktemp -d 2>/dev/null || mktemp -d -t paid-install)"
  trap 'rm -rf "$work"' EXIT INT TERM

  say "Downloading the Paid CLI${version:+ $version} for $key..."
  download "$base/$asset" "$work/$asset" ||
    fail "couldn't download $base/$asset${version:+ (is $version a released version?)}"
  download "$base/SHA256SUMS" "$work/SHA256SUMS" ||
    fail "couldn't download $base/SHA256SUMS"

  expected="$(grep " \*\{0,1\}$asset\$" "$work/SHA256SUMS" | cut -d ' ' -f 1)"
  [ -n "$expected" ] || fail "SHA256SUMS has no line for $asset."
  actual="$(sha256 "$work/$asset")"
  if [ "$actual" != "$expected" ]; then
    fail "the download's SHA-256 is $actual, but the release says $expected. Nothing was installed."
  fi

  tar -xzf "$work/$asset" -C "$work"
  [ -f "$work/paid" ] || fail "$asset has no paid binary in it."
  chmod +x "$work/paid"
  mkdir -p "$install_dir"
  mv -f "$work/paid" "$install_dir/paid"

  installed="$("$install_dir/paid" --version)" ||
    fail "$install_dir/paid was installed but doesn't run."
  say "Installed paid $installed to $install_dir/paid"

  case ":$PATH:" in
    *":$install_dir:"*)
      found="$(command -v paid || true)"
      if [ -n "$found" ] && [ "$found" != "$install_dir/paid" ]; then
        say "Note: $found comes first on your PATH, so \`paid\` runs that one."
      fi
      ;;
    *)
      if [ -n "${PAID_NO_MODIFY_PATH:-}" ]; then
        say "Add $install_dir to your PATH to run paid."
      else
        add_to_path "$install_dir"
      fi
      ;;
  esac
  say "Get started: paid login"
}

main "$@"
