#!/usr/bin/env bash
# Resolves the version a release run publishes.
#
# A published GitHub Release supplies its tag (`v<version>`) and pre-release
# flag. A manual run supplies a pre-release version, because a stable version
# is only ever published through a GitHub Release.
#
# Versions are `X.Y.Z` or `X.Y.Z-<label>.<n>`. The Android version code is
# derived from the version so that every release can only be uploaded once and
# later versions always upgrade earlier ones:
#
#   (X * 10000 + Y * 100 + Z) * 1000 + (n for a pre-release, else 999)
#
# For example 0.2.0-beta.3 is 200003 and 0.2.0 is 200999. The pre-release
# number orders pre-releases of the same version, whatever their label.
set -euo pipefail

case "$GITHUB_EVENT_NAME" in
  release)
    tag="$RELEASE_TAG"
    prerelease="$RELEASE_PRERELEASE"
    ;;
  workflow_dispatch)
    tag="v${INPUT_VERSION#v}"
    prerelease=true
    ;;
  *)
    echo "::error::Unsupported event '$GITHUB_EVENT_NAME'"
    exit 1
    ;;
esac

version="${tag#v}"
if [ "$tag" = "$version" ] || ! [[ "$version" =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)(-([0-9A-Za-z]+)\.([0-9]+))?$ ]]; then
  echo "::error::'$tag' must be v<X.Y.Z> or v<X.Y.Z-label.N>, such as v0.2.0 or v0.2.0-beta.1"
  exit 1
fi
major="$((10#${BASH_REMATCH[1]}))"
minor="$((10#${BASH_REMATCH[2]}))"
patch="$((10#${BASH_REMATCH[3]}))"
pre_number="${BASH_REMATCH[6]}"

if [ -n "$pre_number" ] && [ "$prerelease" != "true" ]; then
  echo "::error::$tag has a pre-release suffix, so the GitHub Release must be marked as a pre-release"
  exit 1
fi
if [ -z "$pre_number" ] && [ "$prerelease" = "true" ]; then
  if [ "$GITHUB_EVENT_NAME" = "workflow_dispatch" ]; then
    echo "::error::Manual runs publish pre-releases only. Use a version such as $version-beta.1, or publish a GitHub Release for $tag."
  else
    echo "::error::A pre-release needs a version with a pre-release suffix, such as $tag-beta.1"
  fi
  exit 1
fi
if [ "$major" -gt 209 ] || [ "$minor" -gt 99 ] || [ "$patch" -gt 99 ]; then
  echo "::error::$tag does not fit the Android version code scheme (major <= 209, minor and patch <= 99)"
  exit 1
fi
if [ -n "$pre_number" ] && { [ "$((10#$pre_number))" -lt 1 ] || [ "$((10#$pre_number))" -gt 998 ]; }; then
  echo "::error::The pre-release number in $tag must be between 1 and 998"
  exit 1
fi

android_version_code="$(( (major * 10000 + minor * 100 + patch) * 1000 + ${pre_number:+10#}${pre_number:-999} ))"
short="$(printf '%s' "$GITHUB_SHA" | cut -c1-7)"
if [ "$prerelease" = "true" ]; then
  play_track=internal
else
  play_track=production
fi

{
  echo "version=$version"
  echo "tag=$tag"
  echo "minor_version=$major.$minor"
  echo "short=$short"
  echo "prerelease=$prerelease"
  echo "android_version_code=$android_version_code"
  echo "play_track=$play_track"
} >> "$GITHUB_OUTPUT"
echo "Releasing $tag (pre-release: $prerelease, Android version code $android_version_code, Play track $play_track)"