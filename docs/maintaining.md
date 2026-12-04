# Maintaining the repository on GitHub

The settings the repository needs on GitHub, which no file in the tree can set: a checklist for the maintainer to apply by hand and tick, in this order, with GitHub's path to each setting as of 2026-10-15. The reasons are in `docs/research/open-sourcing.md`, which follows Astral's "Open source security at Astral"; the files the settings work with are `.github/workflows/`, `.github/dependabot.yml`, `SECURITY.md` and `.github/CODEOWNERS`. `<owner>` stands for the account that holds the repository.

Paths start from the repository's **Settings** tab; "Rules" and "Actions" sit under "Code, planning, and automation" in its sidebar, "Advanced Security" under "Security and quality". A `gh api` line checks the setting once it is applied.

## Before the repository is made public

- [x] The history rewritten, scanned and force-pushed, the old branches deleted or left unpushed (`openspec/changes/archive/2026-10-30-open-sourcing/tasks.md`, task 5.2). (done 2026-10-15; `scripts/check-history.sh --all` clean over 1,334 commits on 2026-10-30)
- [x] GitHub Support asked to remove the cached views and the unreachable objects of the old history, with the repository's name, the number of affected pull requests from `.git/filter-repo/changed-refs` and the "First Changed Commit(s)" that `git filter-repo` printed; or, instead, the rewritten history pushed into a new repository under the same name, which holds no old object (`docs/research/open-sourcing.md`, Removing data). Until one of the two is done, old commits stay reachable by their ids. (done: on 2026-10-30 the old history's head answered "No commit found" and the pull requests into it are gone)
- [x] Dependabot's open pull request into the old history closed; Dependabot opens it again on the new one.

## The maintainer's account

- [x] Two-factor authentication with a passkey or a security key, TOTP at the least, no SMS: your account's **Settings > Password and authentication > Two-factor authentication** and **Passkeys**. Astral's post requires nothing weaker than TOTP. (the maintainer's, read in the web form on 2026-10-30: enabled, a passkey the preferred method)
- [x] Push protection for yourself left on, as it is by default: your account's **Settings > Code security > Push protection for yourself**. (the maintainer's, read in the web form on 2026-10-30: on)

## General

- [x] A description and topics: the repository's front page, **About** (the gear beside it). The community standards count the description. (set 2026-10-30, ten topics)
- [x] **Settings > General > Features**: Issues on; Wikis and Projects off, since the documentation lives in the tree.
- [x] **Settings > General > Pull Requests**: "Automatically delete head branches" on; "Allow merge commits" off, squash and rebase merging on, so that a pull request lands without a merge commit: one of a single commit squashed, one of several atomic commits rebased (the `main` ruleset allows the same two methods).
- [x] The labels the issue templates set, `bug` and `device report`: the **Issues** tab, **Labels > New label**.

## Rules

- [x] A branch ruleset for `main`: **Settings > Rules > Rulesets > New ruleset > New branch ruleset**, named `main`, enforcement **Active**, an empty bypass list (no bypass, the administrator's included), target **Include default branch**, and the rules: (ruleset `main`, 2026-10-30; a first `POST` stored only the deletion and force-push rules and no condition, the `PUT` of the whole definition stored all four, so read the ruleset back after creating it)
  - [x] Restrict deletions.
  - [x] Require a pull request before merging, with 0 required approvals while there is one maintainer, and "Dismiss stale pull request approvals when new commits are pushed".
  - [x] Require status checks to pass: `Audit`, `Linux`, `macOS (Xcode 26)` and `macOS (Xcode 27)`, with "Require branches to be up to date before merging".
    The checks are the names of `ci.yml`'s jobs, so a renamed job needs the list changed with it. A pull request that changes documentation alone skips the Linux and macOS jobs by a job-level `if` (`scripts/ci-changes.sh` classifies it), and a skipped job's check passes; a workflow-level path filter would leave the four checks missing and the pull request blocked, and a matrix job skipped this way reports one check under its unexpanded name, which is why the two macOS jobs are two jobs rather than a matrix.
  - [x] Block force pushes.
- [x] A branch ruleset that keeps disclosure branches from being pushed early, as Astral's does: target `advisory-*` and `internal-*`, rule **Restrict creations**, no bypass. (ruleset `disclosure branches`)
- [x] A tag ruleset: **Settings > Rules > Rulesets > New ruleset > New tag ruleset**, target all tags (`**`), rules **Restrict updates**, **Restrict deletions** and **Block force pushes**, no bypass. (ruleset `tags`)
- [x] A tag ruleset for the releases' tags, Astral's: **Settings > Rules > Rulesets > New ruleset > New tag ruleset**, named `releases`, enforcement **Active**, an empty bypass list, target **Include by pattern** `v*`, rule **Require deployments to succeed** with the environment `release` (below, At the first release): a `v*` tag can then be created only on a commit whose deployment to `release` has succeeded, which the release workflow's gate job makes once the maintainer approves it. No ruleset can name a deployment as a bypass, so this rule stands in for a restricted creation. A tag created inside a deployment still in progress is refused, "Missing successful active release deployment", which is why the publish job runs after the gate and outside the environment. (ruleset `releases`, created through the API on 2026-11-05 and read back whole; tested on a throwaway release, design D2 of `openspec/changes/alpha-release`)
- `gh api repos/<owner>/mobipilot/rulesets` lists the four.

## Actions

- [x] **Settings > Actions > General > Actions permissions**: allow the actions the workflows use, and tick **Require actions to be pinned to a full-length commit SHA**, which fails a workflow that names an action by tag or branch, nested actions included. Every `uses:` is pinned already; zizmor's `unpinned-uses` and `impostor-commit` check them in CI. (allowed: GitHub's own and `jdx/mise-action@*`, `oven-sh/setup-bun@*`, `reactivecircus/android-emulator-runner@*`; `sha_pinning_required` true)
  - `gh api repos/<owner>/mobipilot/actions/permissions` answers `"sha_pinning_required": true`.
- [ ] `rust-lang/crates-io-auth-action@*` added to the same list, the action the release workflow's publish-crates job exchanges its OIDC token with (design D6 of `openspec/changes/alpha-release`): **Settings > Actions > General > Actions permissions**, the box of actions allowed beside GitHub's own, one more line, **Save**. Until then GitHub refuses every run of `release.yml` at startup, a dry run included, naming the action as not allowed (run 42092570045). Then a dry run of `main`, `gh workflow run release.yml --ref main -f version=0.0.0-dryrun5 -f dry_run=true`, whose **Publish to crates.io** packages and verifies the eleven crates and uploads none.
  - `gh api repos/<owner>/mobipilot/actions/permissions/selected-actions` lists it in `patterns_allowed`.
- [x] **Settings > Actions > General > Workflow permissions**: "Read repository contents and packages permissions", and "Allow GitHub Actions to create and approve pull requests" off. Every workflow also starts with `permissions: {}`.
- [x] **Settings > Actions > General > Approval for running fork pull request workflows from contributors**: "Require approval for all external contributors", so that no outside pull request runs a workflow before the maintainer has read it. (`approval_policy` `all_external_contributors`, which the API accepts only once the repository is public)
- [x] **Settings > Actions > General > Artifact and log retention**: 90 days, which the benchmarks' trend relies on (`docs/research/ci-benchmarks.md`). (read in the web form on 2026-10-30: 90 days, the maximum)

## Advanced Security

- [x] **Settings > Advanced Security > Dependabot alerts**: Enable; and **Dependabot security updates**: Enable, which a public repository has on by default. Version updates come from `.github/dependabot.yml`, each after 7 days.
- [x] **Settings > Advanced Security > Secret Protection**: Enable, free for a public repository; then **Push protection**: Enable.
- [x] **Settings > Advanced Security > Private vulnerability reporting**: Enable, the channel `SECURITY.md` and `CODE_OF_CONDUCT.md` name.
  - `gh api repos/<owner>/mobipilot/private-vulnerability-reporting` answers `{"enabled": true}`.
- [x] Optional: **Settings > Advanced Security > Code scanning > CodeQL analysis > Set up > Default**, for Rust and GitHub Actions, free for a public repository; it is what OpenSSF Scorecard's SAST check counts. (configured for Rust and GitHub Actions: the API's `languages` has no `rust`, so Rust was ticked in the web form on 2026-10-30, which starts a full scan)

## Publication

- [x] **Settings > General > Danger Zone > Change repository visibility > Change to public**, once everything above is ticked. (public since 2026-10-30)
- [x] **Insights > Community Standards**: every item ticked but content reports, which only an organization's repositories have. (the API's community profile reads 100%)
- [x] The first runs of `ci.yml` green on `main`, and a scheduled or dispatched run of `benchmarks.yml` (its first run follows the visibility change, since Actions was blocked by the account's billing). (ci.yml green on main at b673ffe, run 41034872053, once pull request #15 had made two wall-clock tests assert what the fake guarantees, the first run having failed one per macOS job and its rerun the same two; benchmarks.yml dispatched with the micro suite, run 41034955381, Linux green and macOS failing its A/B of main against itself by the runner's noise, which ci-benchmarks task 2.1 measures)

## At the first release

- [x] **Settings > General > Releases > Enable release immutability**, before the first release: a release's tag and assets can then not change, and each release gets an attestation. (enabled through the API on 2026-11-05, `gh api -X PUT repos/<owner>/mobipilot/immutable-releases`, after the throwaway release of the tag ruleset's test was deleted)
  - `gh api repos/<owner>/mobipilot/immutable-releases` answers `"enabled": true`.
- [x] **Settings > Environments > New environment** named `release`: **Required reviewers**, the maintainer, and **Deployment branches and tags > Selected branches and tags** with the branch `main` alone. The release workflow's gate job runs in it; the publish job runs after the gate, outside it, with no cache. (created through the API on 2026-11-05: `PUT repos/<owner>/mobipilot/environments/release` with the maintainer as reviewer and custom branch policies, then the branch policy `main`; read back)
  - `gh api repos/<owner>/mobipilot/environments/release` lists the `required_reviewers` and `branch_policy` rules, and `.../environments/release/deployment-branch-policies` the branch `main` alone.
- [ ] Optional: in the same environment, untick **Allow administrators to bypass configured protection rules**, so that no one starts the gate without the review. The REST API has no field for it, and it reads `"can_admins_bypass": true`.
- [x] Artifact attestations for the binaries: the release workflow's build job attests each tarball and its binaries (design D2 of `openspec/changes/alpha-release`).
- [x] crates.io, the first publish, by hand: a trusted publisher can be added only to a crate that exists, "initial publish requires an API token". The eleven crates in dependency order, `cargo publish --locked -p <crate>` each from a clean checkout of `main` after `cargo login`, the order of the release workflow's publish-crates job; crates.io lets a burst of five new crates through and then one about every ten minutes, answering 429 with the time to try again. (done 2026-11-05 by the maintainer, `0.1.0-alpha.1` from `620f0e0`, 17:09 to 18:09 UTC, five in the burst and six throttled; `cargo install mobipilot --version 0.1.0-alpha.1` built the CLI and it printed the version; design D6 of `openspec/changes/alpha-release`)
- [ ] crates.io, the first publish's token: `cargo logout` on the host that published, and the token revoked on crates.io, the avatar's menu, **Account Settings > API Tokens**, **Revoke**. Trusted publishing needs no stored token.
- [ ] crates.io, a trusted publisher per crate, before the next release run that publishes, since the run's token covers only the crates whose trusted publisher matches it and the job stops at the first crate it may not publish: on crates.io, signed in as the crates' owner, for each of `mobipilot-protocol`, `mobipilot-wire`, `mobipilot-simulator-reader`, `mobipilot-mirror`, `mobipilot-ios-runner`, `mobipilot-android`, `mobipilot-simulator`, `mobipilot-ios`, `mobipilot-daemon`, `mobipilot` and `mobipilot-mcp`, the crate's **Settings** (`https://crates.io/crates/<crate>/settings`), **Trusted Publishing**, **Add**: Publisher **GitHub**, Repository owner and Repository name the two halves of `gesposito/mobile-agent` (the form fills both from the crate's repository), Workflow filename `release.yml`, Environment name `release`, **Add**. A trusted publisher on crates.io does not expire, unlike npm's, which must publish within 48 hours: crates.io keeps the configuration with its creation date alone. Then, once a release run has published through them, each crate's **Require trusted publishing for all new versions** in the same section, which refuses an API token for the crate.
  - Each crate's settings list the publisher `gesposito/mobile-agent`, `release.yml`, `release`; the next release run's **Publish to crates.io** summary names each crate published.
- [ ] npm, the organisation: on npmjs.com, signed in with two-factor authentication, the avatar's menu, **Add Organization**, named `mobipilot`, on the free plan, for public packages. The four packages are `@mobipilot/cli` and `@mobipilot/cli-darwin-arm64`, `-linux-x64` and `-linux-arm64` (design D7 of `openspec/changes/alpha-release`).
- [ ] npm, the first publish, by hand: a trusted publisher can be added only to a package that exists. In an empty directory, from a checkout of `main`, with the version of a published release and npm prompting for the second factor at each publish:
  ```sh
  version=0.1.0-alpha.1
  mkdir dist npm
  gh release download "v$version" -R gesposito/mobile-agent -D dist -p '*.tar.gz' -p '*.tar.gz.sha256'
  for tarball in dist/*.tar.gz; do
    gh attestation verify "$tarball" -R gesposito/mobile-agent --signer-workflow gesposito/mobile-agent/.github/workflows/release.yml
  done
  <checkout>/npm/pack.sh "$version" dist npm      # the four packages, each listing exactly its files
  npm login
  for package in cli-darwin-arm64 cli-linux-x64 cli-linux-arm64 cli; do
    npm publish "./npm/mobipilot-$package-$version.tgz" --access public --tag alpha
  done
  npm logout
  ```
  - `npm view @mobipilot/cli dist-tags` names the version under `alpha`, and `npx -y --package=@mobipilot/cli@alpha mobipilot --version` prints it on a host with no checkout.
- [ ] npm, a trusted publisher per package, within the 48 hours before the release run that publishes to npm next, since one that has not published by then expires: on npmjs.com, each package's **Settings > Trusted publishing > GitHub Actions**, Organization or user and Repository the two halves of `gesposito/mobile-agent`, Workflow filename `release.yml`, Environment name `release`, and under **Allowed actions** `npm publish` ticked, which configurations created after 2026-09-03 leave off. The same from npm 11.15.0 or newer: `npm trust github @mobipilot/<package> --repo gesposito/mobile-agent --file release.yml --env release --allow-publish --yes` for each of the four. Then, once the run has published, each package's **Settings > Publishing access > Require two-factor authentication and disallow tokens**, which leaves trusted publishing working.

A release, once the items above are ticked: the version in `Cargo.toml`'s `[workspace.package]` and its section in `CHANGELOG.md` headed `## <version> — <YYYY-MM-DD>`, the day of the release, on `main` through a pull request; then **Actions > Release > Run workflow** on `main` with the version and **dry_run** unticked, or `gh workflow run release.yml --ref main -f version=<version> -f dry_run=false`. Once every target is built and verified, the run waits on its **Release gate**: **Review deployments**, tick `release`, **Approve and deploy**. The publish job then creates the pre-release and its tag `v<version>`; a version other than the workspace's, or a section that is missing, undated or empty, is refused before anything is built. Once the release is published, **Publish to npm** and **Publish to crates.io** wait on `release` together, and a second **Review deployments**, `release` ticked, **Approve and deploy**, starts both, GitHub's review choosing environments rather than jobs: the first publishes the four npm packages the run packed from its tarballs, with provenance, under the prerelease's tag, and the second the eleven crates in dependency order, from the dispatched commit, through crates.io's trusted publishing. A package or a crate whose version its registry holds already is skipped, so **Re-run failed jobs** finishes a run that stopped halfway, after one more review.
