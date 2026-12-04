#!/usr/bin/env bash
# Installs the prebuilt mobipilot binaries from this fork's latest release
# (or the tag in $1), so that nothing is compiled locally. Needs `gh` signed in.
#
# Usage: scripts/install.sh [tag]      BIN_DIR=~/.local/bin by default
set -euo pipefail

repo=BuiHung1612/mobile-agent
bin=${BIN_DIR:-$HOME/.local/bin}
[ "$(uname -sm)" = "Darwin arm64" ] || { echo "only macOS on Apple silicon has a prebuilt binary; build from source" >&2; exit 1; }

tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
name=mobipilot-aarch64-apple-darwin
# `latest` skips pre-releases, so take the newest release of any kind
tag=${1:-$(gh release list -R "$repo" --limit 1 --json tagName -q '.[0].tagName')}
gh release download "$tag" -R "$repo" -p "$name.tar.gz" -p "$name.tar.gz.sha256" -D "$tmp"
(cd "$tmp" && shasum -a 256 -c "$name.tar.gz.sha256" && tar -xzf "$name.tar.gz")

mkdir -p "$bin"
install -m 755 "$tmp/$name"/mobipilot{,-daemon,-mcp} "$bin/"
# a downloaded binary may carry the quarantine flag
xattr -d com.apple.quarantine "$bin"/mobipilot{,-daemon,-mcp} 2>/dev/null || true
"$bin/mobipilot" --version
case ":$PATH:" in *":$bin:"*) ;; *) echo "add $bin to PATH" ;; esac
