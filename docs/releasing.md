# Releasing

How a version of Cambrian is built, tried and published. A tag has two numbers, `vMAJOR.MINOR`, without leading zeroes. There are no patch releases: a fix is a new minor.

## Running the release

Two workflows on GitHub's Actions page publish a release, and work its version out from the tags that exist (`.github/scripts/next-version.sh`), so that a release cannot skip one.

- **Release minor → Run workflow**, on `master`, releases the next minor: `v0.4` after `v0.3`. The first release is `v0.1`. The run fails when `master` has no commit since the last release.
- **Release major → Run workflow**, on `master`, releases the next major: `v1.0` after `v0.4`. You type that tag to confirm, and the run fails unless it matches the version that the workflow worked out.

Both take the commit that is on the branch when they start. They then:

1. run the tests on Linux and Windows (`tests.yml`);
2. pack the browser for Linux and Windows, and start each package (`package.yml`);
3. create the tag, upload the packages and `SHA256SUMS` to a draft release, and publish the draft.

No local tag, version edit or extra token is needed. `cambrian --version` prints the tag.

## The packages

| File | For |
| --- | --- |
| `cambrian-linux-x86_64.deb` | Ubuntu 22.04, Debian 12, and later. Installs the browser in `/opt/cambrian`, a menu entry, and Chromium's sandbox helper. |
| `cambrian-linux-x86_64.tar.gz` | Other distributions with the C library of Ubuntu 22.04 (glibc 2.35) or a later one. Its `README` says what Chromium's sandbox may need. |
| `cambrian-windows-x86_64.zip` | Windows 10 and later. |
| `cambrian-macos-arm64.zip` | macOS 12 and later on Apple silicon, with `Cambrian.app`. |

`packaging/package.sh` makes them, and `packaging/smoke.py` starts one: it opens a web page whose script has to run, and a document that has to get its confined app process.

## macOS

A release does not wait for macOS, because GitHub is often short of macOS machines. The same run builds and tests the browser there too (`macos.yml`). When that succeeds, the last job adds the package to the published release and its checksum to `SHA256SUMS` (`.github/scripts/attach-assets.sh`). When it fails or never gets a machine, the release stays without a macOS package; **Re-run failed jobs** builds it again.

The package is signed without a name, which is enough for a Mac to run it and not enough for macOS to trust it: the user has to allow it once. Signing it properly takes an Apple Developer account.

## Maintaining an older major

`master` carries the newest major. To fix a bug in an older one, make a branch from its last tag, named after the major, such as `v1` from `v1.8`, commit the fix there and push it. **Release minor** on that branch releases `v1.9`, which does not become the latest release.

## When a step fails

- **Before the tag exists:** fix the cause and start a new run.
- **After the tag was created, before the draft release:** use **Re-run failed jobs**. The run keeps its commit and its packages, and takes the same tag again. No newer version is released while the newest tag has no published release.
- **While uploading the draft, or while publishing it:** delete the draft, keep its tag, and use **Re-run failed jobs**.

An existing tag is never moved, and the files of a published version are never replaced.
