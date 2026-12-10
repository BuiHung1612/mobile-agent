#!/usr/bin/env bash
# Verifies a release's tarball in DIR (the tarball and its .sha256 beside it)
# the way release.yml's verify jobs do, on a Mac with Apple silicon:
#   - the sha256 file matches the tarball;
#   - the tarball and its three binaries have a build provenance attestation
#     signed by release.yml of this repository, on a GitHub-hosted runner,
#     from the commit SHA;
#   - `mobipilot --version` prints the tag and the first 12 digits of SHA.
#   GITHUB_REPOSITORY=owner/repo GITHUB_SHA=<40 hex> GH_TOKEN=... \
#     scripts/verify-release.sh DIR v0.1.0-alpha.6
set -euo pipefail

dir=${1:?usage: scripts/verify-release.sh DIR TAG}
tag=${2:?usage: scripts/verify-release.sh DIR TAG}
repo=${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is not set}
sha=${GITHUB_SHA:?GITHUB_SHA is not set}
name=mobipilot-aarch64-apple-darwin

cd "$dir"
ls -l
verify() {
  gh attestation verify "$1" -R "$repo" \
    --signer-workflow "$repo/.github/workflows/release.yml" \
    --source-digest "$sha" --deny-self-hosted-runners
}

shasum -a 256 -c "$name.tar.gz.sha256"
verify "$name.tar.gz"
tar -xzf "$name.tar.gz"
for bin in mobipilot mobipilot-daemon mobipilot-mcp; do
  verify "$name/$bin"
done

expected="mobipilot $tag (${sha:0:12})"
printed=$("$name/mobipilot" --version)
if [ "$printed" != "$expected" ]; then
  echo "::error::mobipilot --version printed '$printed', not '$expected'"
  exit 1
fi
echo "$printed"
"$name/mobipilot-daemon" --version
"$name/mobipilot-mcp" --version
