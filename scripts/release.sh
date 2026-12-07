#!/usr/bin/env bash
# Releases TAG from this machine, by what the machine can build:
#   macOS arm64     builds the three binaries and publishes the release
#                   (the jar comes from a local build, else the release);
#   anything else   builds the Android agent jar and attaches it to the
#                   release (a draft, until the Mac publishes it).
# Same gates as fork-release.yml: a clean tree, a pushed commit, CI passed.
#   scripts/release.sh v0.1.0-alpha.2 [--dry-run]
set -euo pipefail

tag=${1:?usage: scripts/release.sh TAG [--dry-run]}
dry=${2:-}
cd "$(dirname "$0")/.."
target=aarch64-apple-darwin
jar=agent-android/dist/mobipilot-android.jar
sha=$(git rev-parse HEAD)
repo=$(gh repo view --json nameWithOwner -q .nameWithOwner)

run() { echo "+ $*"; [ -n "$dry" ] || "$@"; }

git diff --quiet HEAD || { echo "the working tree has uncommitted changes" >&2; exit 1; }
git fetch -q origin main
git merge-base --is-ancestor "$sha" origin/main || { echo "$sha is not pushed to origin/main" >&2; exit 1; }
[ "$(gh run list --workflow CI --commit "$sha" --status success --json databaseId --jq length)" -gt 0 ] ||
  { echo "CI has not passed on $sha" >&2; exit 1; }

have_release() { gh release view "$tag" >/dev/null 2>&1; }
flags=(--target "$sha" --generate-notes)
case "$tag" in *-*) flags+=(--prerelease) ;; esac

if [ "$(uname -s)" != Darwin ] || [ "$(uname -m)" != arm64 ]; then
  run agent-android/build.sh
  if ! have_release; then run gh release create "$tag" --draft "${flags[@]}"; fi
  run gh release upload "$tag" "$jar" --clobber
  echo "jar attached to $tag; run this on the Mac to build and publish it"
  exit 0
fi

# ponytail: no Kotlin here means the jar of the release, which another machine must have attached first
if ! { command -v kotlinc >/dev/null && [ -n "${ANDROID_HOME:-}" ]; } || [ -n "${USE_RELEASE_JAR:-}" ]; then
  mkdir -p "$(dirname "$jar")"
  run gh release download "$tag" -p mobipilot-android.jar -D "$(dirname "$jar")" --clobber
else
  run agent-android/build.sh
fi

export MOBIPILOT_RELEASE=$tag MOBIPILOT_JAR=$PWD/$jar
export MOBIPILOT_EMULATOR_PROTO=$PWD/crates/android/proto/emulator_controller.proto
run cargo build --release --locked -j2 --target "$target" -p mobipilot -p mobipilot-daemon -p mobipilot-mcp

dir=target/$target/release
name=mobipilot-$target
if [ -z "$dry" ]; then
  "$dir/mobipilot" --version
  if grep -q /opt/homebrew <<< "$(otool -L "$dir/mobipilot-daemon")"; then
    echo "the daemon links a library from Homebrew" >&2; exit 1
  fi
  rm -rf dist && mkdir -p "dist/$name"
  cp "$dir"/{mobipilot,mobipilot-daemon,mobipilot-mcp} THIRD-PARTY-NOTICES.md "dist/$name/"
  tar -C dist -czf "dist/$name.tar.gz" "$name"
  (cd dist && shasum -a 256 "$name.tar.gz" > "$name.tar.gz.sha256")
fi

if have_release; then
  run gh release upload "$tag" dist/*.tar.gz dist/*.sha256 --clobber
  run gh release edit "$tag" --draft=false
else
  run gh release create "$tag" dist/*.tar.gz dist/*.sha256 "${flags[@]}"
fi

# The tap, best effort with this machine's git credentials: CI does it with a deploy key.
if [ -z "$dry" ]; then
  sum=$(cut -d' ' -f1 "dist/$name.tar.gz.sha256")
  tap=$(mktemp -d)
  if git clone -q --depth 1 git@github.com:BuiHung1612/homebrew-tap.git "$tap"; then
    sed -i '' \
      -e "s#^  url .*#  url \"https://github.com/$repo/releases/download/$tag/$name.tar.gz\"#" \
      -e "s#^  version .*#  version \"${tag#v}\"#" \
      -e "s#^  sha256 .*#  sha256 \"$sum\"#" "$tap/Formula/mobipilot.rb"
    git -C "$tap" diff --quiet || {
      git -C "$tap" commit -qam "mobipilot ${tag#v}" && git -C "$tap" push -q origin HEAD:main
    }
  else
    echo "the tap was not updated (no access); sha256 is $sum" >&2
  fi
fi
