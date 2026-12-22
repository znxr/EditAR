#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/../.."

fail() { echo "::error::$1" >&2; exit 1; }

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
LOCK=$(awk '/^name = "editar"$/{getline; sub(/version = "/,""); sub(/"$/,""); print; exit}' Cargo.lock)
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "unexpected version '$VERSION'"
[ "$VERSION" = "$LOCK" ] || fail "Cargo.lock has editar $LOCK, Cargo.toml has $VERSION"
grep -qF "## [$VERSION]" CHANGELOG.md || fail "CHANGELOG.md has no '## [$VERSION]' section"

KIND=rehearsal
FULL=$VERSION
if [ "$GITHUB_REF_TYPE" = tag ]; then
  if [ "$GITHUB_REF_NAME" = "v$VERSION" ]; then
    KIND=final
    BRANCH=master
    git tag --points-at HEAD | grep -qE "^v${VERSION//./\\.}-rc\.[0-9]+$" \
      || fail "this commit was never a release candidate of $VERSION"
  elif [[ "$GITHUB_REF_NAME" =~ ^v"$VERSION"-rc\.[1-9][0-9]*$ ]]; then
    KIND=candidate
    BRANCH="release/$VERSION"
    FULL=${GITHUB_REF_NAME#v}
  else
    fail "tag $GITHUB_REF_NAME does not match $VERSION"
  fi
  git merge-base --is-ancestor HEAD "origin/$BRANCH" || fail "this commit is not in $BRANCH"
  for workflow in ci.yml package.yml features.yml; do
    passed=$(gh run list --workflow "$workflow" --commit "$(git rev-parse HEAD)" --status success --json databaseId --jq length)
    [ "$passed" -gt 0 ] || fail "$workflow has not passed on this commit"
  done
fi

echo "version=$FULL"
echo "section=$VERSION"
echo "kind=$KIND"
