# Contributing an extension

Every extension here is reviewed by a person before it's published, every update too. The
rules below are what the review holds you to; the checks in `scripts/check.sh` enforce the
ones a script can.

## Rules

1. **An OSI-approved license.** The store takes your source, builds it, signs it and hands
   the result to other people. That needs a license that lets reviewers read and build it,
   users run it, and maintainers keep fixing it if you stop answering. This repository is
   MIT; an extension may carry its own OSI license file instead.
2. **An id you can claim.** The id is the identity Chita keys everything on: the approval a
   user gave, updates, revocation. It must be something you provably control: a domain you
   own (`com.example.notes`, checked by the reviewer), or `io.github.<your user>.<name>`,
   which CI checks against the pull request's author. Once published, an id belongs to its
   folder's owners (`.github/CODEOWNERS`).
3. **Every server by name.** `network` lists the hosts an extension connects to, and Chita
   asks the user before it goes to each. The README names every one and says what is sent
   there and why; CI refuses a host it doesn't name.
4. **Readable source only.** No prebuilt modules, no vendored binaries, no blobs in source
   files. Dependencies come from crates.io or npm by name and version, with the lockfile
   committed. The only build that's ever signed is CI's, from the merged source.
5. **The least it needs.** Ask for `selected` rather than `folder`, `folder` rather than a
   path, and no tool you don't use. The risk badge users see follows the manifest.
6. **A version bump for every change** users get. `version` in `extension.json`, and a line
   in the extension's CHANGELOG.

## Betas

To have people try a version before everyone gets it, give it a pre-release, as semver
writes it: `"version": "1.4.0-beta.1"`, then `1.4.0-beta.2`, and `1.4.0` when it's ready.
A beta is published like any version, as a GitHub pre-release, and listed apart, in
`betas.json`: only those who turn on **Get Beta Versions** for your extension (on its store
page or in Settings › Extensions; on by default with Chita's Nightly channel) get it, and
Chita's from before betas never see it. When `1.4.0` is out it replaces the betas, for
everyone. Chita shows a Beta badge beside a beta, and beside any version before 1.0.

## How

Where commands and columns show is up to your manifest: see [sdk/MANIFEST.md](sdk/MANIFEST.md).

1. Fork, and make `extensions/<your id>/` with `.tool/chita ext new` (see the README).
   Write the extension on `sdk/rust` (`--sdk sdk/rust`) or `sdk/assemblyscript`. Add
   `screenshots/`: 1 to 10 PNG or JPEG pictures of it in Chita, at most 4 MB and 4096 pixels
   a side, named with letters, digits, dots, dashes and underscores (`1-changes.png`): the
   store shows them in that order.
2. Run `scripts/check.sh extensions/<your id>` locally: it reads the manifest the way Chita
   does, refuses what the rules refuse, builds, tests, and checks the module's size.
3. Open a pull request. The template asks what the extension does and why it needs each
   permission. CI runs the same checks with no secrets on a fresh runner, and prints the
   manifest and the permissions diff in the job summary for the reviewer.
4. A maintainer reads the diff. Anything that adds a permission or a tool is read twice.
5. Merged, the publish workflow builds it from `main`, packs and signs it with the store's
   key, publishes the package as a release (`<id>-<version>`) and lists it in the catalog.
   Chita picks it up within a day.

## The security review

Every pull request gets a "Security review" section in the job summary, written by
`scripts/check.sh`: whether the permissions changed since `main` and how, every place in the
source where the extension asks Chita for a file, a folder, a write or a tool run, which
dependencies are new, and whether there is a build script or a procedural macro (code that
runs at build time, on the reviewer's machine and on CI). The advisories job checks the
lockfile against the RustSec database. None of this decides anything: the reviewer reads
those places first, and nothing merges without that reading. At runtime the host is
sandboxed whatever the review missed, and revocation covers what slips through.

## What reviewers look at

- What the source does with what it's granted, and whether it needs what it asks for.
- Dependencies added, and what they pull in (the lockfile diff).
- Build scripts and macros: they run on the reviewer's machine and on CI.
- The changelog says what changed; the version moved.
