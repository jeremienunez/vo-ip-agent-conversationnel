#!/usr/bin/env bash
# Print the notes of a version, taken from CHANGELOG.md. Fails when the tag,
# Cargo.toml and CHANGELOG.md do not agree.
#
#   ./scripts/release-notes.sh v0.2.0
set -euo pipefail
cd "$(dirname "$0")/.."

tag=${1:?usage: release-notes.sh <tag>}
version=${tag#v}

declared=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
if [ "$declared" != "$version" ]; then
  echo "The tag is $tag, but Cargo.toml says $declared" >&2
  exit 1
fi

notes=$(awk -v title="## [$version]" '
  index($0, "## [") == 1 { inside = index($0, title) == 1; next }
  /^---$/ { inside = 0 }
  inside
' CHANGELOG.md)
if [ -z "$notes" ]; then
  echo "CHANGELOG.md has no section [$version]" >&2
  exit 1
fi
echo "$notes"
