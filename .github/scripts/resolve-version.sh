#!/usr/bin/env bash
set -euo pipefail

workspace_version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
if [ -z "$workspace_version" ]; then
  echo "::error::Could not read [workspace.package] version from Cargo.toml"
  exit 1
fi

short="$(printf '%s' "$GITHUB_SHA" | cut -c1-7)"
tag_version="$workspace_version"
prerelease=false

if [ "$GITHUB_REF_TYPE" = "tag" ]; then
  case "$GITHUB_REF_NAME" in
    v*) ;;
    *)
      echo "::error::Release tags must start with 'v' (got '$GITHUB_REF_NAME')"
      exit 1
      ;;
  esac
  tag_version="${GITHUB_REF_NAME#v}"
  if [ "$tag_version" != "$workspace_version" ]; then
    echo "::error::Tag '$GITHUB_REF_NAME' does not match [workspace.package] version '$workspace_version' in Cargo.toml"
    exit 1
  fi
  version="$tag_version"
  case "$version" in
    *-*) prerelease=true ;;
  esac
else
  version="${workspace_version}+sha.${short}"
fi

{
  echo "version=$version"
  echo "tag_version=$tag_version"
  echo "short=$short"
  echo "prerelease=$prerelease"
} >> "$GITHUB_OUTPUT"
echo "MATTRAX_VERSION=$version" >> "$GITHUB_ENV"
echo "Building version $version (tag version: $tag_version, prerelease: $prerelease)"
