# @mobipilot/cli-darwin-arm64

The `mobipilot`, `mobipilot-daemon` and `mobipilot-mcp` binaries of [mobipilot](https://github.com/BuiHung1612/mobile-agent) for macOS on Apple silicon (`aarch64-apple-darwin`), with their `THIRD-PARTY-NOTICES.md`, as the release's tarball `mobipilot-<version>-aarch64-apple-darwin.tar.gz` holds them. Install [`@mobipilot/cli`](https://www.npmjs.com/package/@mobipilot/cli), whose commands run them: this package has no command of its own and no install script, and npm installs it with `@mobipilot/cli` on such a host alone.

Each binary carries the attestation of the release workflow's run that built it, which `gh attestation verify bin/mobipilot -R BuiHung1612/mobile-agent` checks in the package's directory.

Experimental, pre-release: the drivers use private Apple Simulator frameworks, Apple's developer services on an iPhone and hidden Android APIs; the command-line and MCP interfaces may change between alphas. MIT License.
