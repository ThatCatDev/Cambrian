#!/usr/bin/env bash
# semantic-release runs this with the version it has worked out, before it
# releases anything (.releaserc.json, `verifyReleaseCmd`).
#
# The first job of release.yml only asks what the version would be, and this
# hands it on to the jobs that build. The publishing job sets EXPECT to that
# tag: the packages say it when asked for their version, so a release under
# another number is refused. That happens when another release came out while
# this one was built.
set -euo pipefail
tag="v$1"
if [[ -n "${EXPECT:-}" && "$EXPECT" != "$tag" ]]; then
    echo "::error::The next release is $tag by now, and the packages were built as $EXPECT. Start the run again from its first job." >&2
    exit 1
fi
if [[ -n "${GITHUB_OUTPUT:-}" ]]; then echo "version=$tag" >> "$GITHUB_OUTPUT"; fi
echo "The release is $tag." >&2
