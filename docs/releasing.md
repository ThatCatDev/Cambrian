# Releasing

How a version of Cambrian is built, tried and published. Nobody picks a version or writes a tag by hand: the commits on `master` decide.

## Versions

A tag has three numbers, as `v0.4.0`, because the tool that works them out asks for three. Only the first two are used. There are no patch releases: a fix is a new minor, like a feature, so the third number stays 0.

| A commit on `master` that starts with | Gives |
| --- | --- |
| `feat:`, `fix:`, `perf:`, `revert:` | The next minor: `v0.4.0` after `v0.3.0` |
| Any kind with `!` before the colon | The next minor while the version is below 1.0, the next major after |
| `docs:`, `test:`, `refactor:`, `style:`, `build:`, `ci:`, `chore:` | No release |

A pull request is squashed into one commit whose first line is its title, so the title is what counts. [CONTRIBUTING.md](../CONTRIBUTING.md#commits-and-pull-requests) says what each kind is for, and a workflow fails a pull request whose title names none.

## What a push to `master` does

The *Release* workflow (`.github/workflows/release.yml`) runs for every push to `master`:

1. It asks [semantic-release](https://semantic-release.gitbook.io/) what the commits since the last tag call for (`.releaserc.json`). The answer is a version or nothing.
2. It runs the tests on Linux and Windows (`tests.yml`), and packs the browser for Linux and Windows and starts each package (`package.yml`). With a version, the packages are built under it: `cambrian --version` prints the tag.
3. With a version, and once step 2 has passed, semantic-release pushes the tag, uploads the packages and `SHA256SUMS` to a draft release with notes written from the commits, and publishes the draft.

With nothing to release, the run stops after step 2, and is then only the tests of `master`.

When two changes are merged close together, the run of the older one finds that `master` has moved on and releases nothing. The run of the newer one releases both.

No local tag, version edit or extra token is needed. Nothing is written back to the repository but the tag: no changelog file is kept (the notes are on the Releases page), and the `version` in each `Cargo.toml` stays as it is.

## The first release

semantic-release counts from the last tag, and with no tag at all it would call the first release 1.0.0. So nothing is released until a first tag exists. It is pushed once, by hand, on a commit of `master`:

```sh
git tag v0.0.0 <commit>
git push origin v0.0.0
```

The first `feat:` or `fix:` merged after that commit gives `v0.1.0`.

## 1.0 and after

Below 1.0 a breaking change raises the minor number, because a rule in `.releaserc.json` (`"breaking": true` → `"minor"`) holds semantic-release back from 1.0.0 at the first `!`. To declare 1.0, take that rule out in a pull request whose title has a `!`: the release it causes is `v1.0.0`, and later breaking changes give `v2.0.0` and so on.

## The packages

| File | For |
| --- | --- |
| `cambrian-linux-x86_64.deb` | Ubuntu 22.04, Debian 12, and later. Installs the browser in `/opt/cambrian`, a menu entry, and Chromium's sandbox helper. |
| `cambrian-linux-x86_64.tar.gz` | Other distributions with the C library of Ubuntu 22.04 (glibc 2.35) or a later one. Its `README` says what Chromium's sandbox may need. |
| `cambrian-windows-x86_64.zip` | Windows 10 and later. |
| `cambrian-macos-arm64.zip` | macOS 12 and later on Apple silicon, with `Cambrian.app`. |

`packaging/package.sh` makes them, and `packaging/smoke.py` starts one: it opens a web page whose script has to run, and a document that has to get its confined app process.

## macOS

A release does not wait for macOS, because GitHub is often short of macOS machines. The same run builds and tests the browser there too (`macos.yml`). When that succeeds, the last job adds the package to the published release, with its checksum in a file of its own, `cambrian-macos-arm64.zip.sha256`: `SHA256SUMS` lists the Linux and Windows packages alone. When the build fails or never gets a machine, the release stays without a macOS package; **Re-run failed jobs** builds it again.

The package is signed without a name, which is enough for a Mac to run it and not enough for macOS to trust it: the user has to allow it once. Signing it properly takes an Apple Developer account.

## Maintaining an older major

Not set up. Releases are made from `master` alone. semantic-release can release from a branch such as `1.x`; that needs the branch added to `.releaserc.json` and to the events `release.yml` runs on.

## When a step fails

- **A test or a package fails:** nothing was released. Fix the cause in a new pull request; its run releases what this one would have.
- **The release is refused because its version has changed:** another release came out while this one was built, so the packages carry the wrong number. Use **Re-run all jobs**, which builds them again under the new one.
- **The tag was pushed and the release is missing or still a draft:** semantic-release takes a tag to mean that the version is out, so a re-run would do nothing. Delete the draft if there is one, delete the tag (`git push origin :v0.4.0`), and use **Re-run failed jobs**.
- **The macOS package is missing:** see above.

The files of a published version are never replaced.
