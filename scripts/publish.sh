#!/bin/bash
# Publishes what a release built and signed. release.yml and mac-intel.yml run it, with gh.
#
#   publish.sh release <folder>       a new release with all its files, for the version in Cargo.toml
#   publish.sh intel <folder> <tag>   adds the files for Intel Macs to a release that is out
#
# Both can run again after they stopped anywhere. A version that is out is never replaced.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
what=$1
folder=$2
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$here/../Cargo.toml" | head -n 1)
tag=v$version
repository=repos/$GH_REPO

fail() {
  echo "::error::Not published. $1"
  exit 1
}
say() {
  echo "$1"
  echo "$1" >>"${GITHUB_STEP_SUMMARY:-/dev/null}"
}
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9a-z.]+)?$ ]] || fail "Cargo.toml has no version"

# Name and checksum of files here, and of those a release has, in the same form.
sums() { (cd "$folder" && sha256sum -- "$@" | sed 's/^\([0-9a-f]*\) [ *]\(.*\)$/\2 sha256:\1/' | LC_ALL=C sort); }
# <id of the release> <beginning of names, or empty for all>
uploaded() {
  gh api --paginate "$repository/releases/$1/assets?per_page=100" \
    --jq ".[] | select(.state == \"uploaded\" and (.name | startswith(\"$2\"))) | \"\(.name) \(.digest)\"" | LC_ALL=C sort
}
# <id of the release> <beginning of names, or empty> <files>: whether GitHub has these as they are here. It can take a moment to say so.
same() {
  local id=$1 only=$2 try
  shift 2
  for try in 1 2 3 4 5; do
    test "$try" = 1 || sleep 5
    if diff <(sums "$@") <(uploaded "$id" "$only"); then return; fi
  done
  fail "GitHub has other files than were built"
}
# The commit of the tag. Empty without one.
tagged() {
  gh api "$repository/git/matching-refs/tags/$tag" --jq ".[] | select(.ref == \"refs/tags/$tag\") | .object.sha"
}
# The numbers of the releases with this tag: <true for drafts, or false>
releases() {
  gh api --paginate "$repository/releases?per_page=100" --jq ".[] | select(.tag_name == \"$tag\" and .draft == $1) | .id"
}

release() {
  local mac=Lux-mac-apple-silicon commit out newest id drafts early=() latest=(--latest)
  local files=(Lux.exe update.toml update.sig Lux-Setup.exe "lux-tty-$version-linux-x64.tar.gz"
    "lux-tty_${version}_amd64.deb" "lux-tty-$version-x86_64.AppImage" "lux-tty-$version-x86_64.AppImage.zsync" "$mac.dmg" "$mac.toml" "$mac.sig" LICENSE THIRD-PARTY.md x11-source.tar)

  commit=$(tagged)
  out=$(releases false)
  if [[ -n $out ]]; then
    [[ $commit == "$GITHUB_SHA" ]] || fail "$tag is out already. Raise the version in Cargo.toml"
    say "$tag is out already, from this commit. Nothing was changed"
    return
  fi
  # An old tag would win over --target, and the release would point to another commit.
  [[ -z $commit || $commit == "$GITHUB_SHA" ]] || fail "The tag $tag is there already, on another commit"
  # Such as an old run that is started again. It would take "latest" back. With ~ a beta sorts before its finished version.
  newest=$(gh api --paginate "$repository/releases?per_page=100" \
    --jq '.[] | select(.draft == false and .prerelease == false) | .tag_name' | sort -V | tail -n 1)
  [[ $(printf '%s\n' "$newest" "${tag/-/\~}" | sort -V | tail -n 1) == "${tag/-/\~}" ]] ||
    fail "$newest is out, which is newer than $tag. Raise the version in Cargo.toml"

  rm -f "$folder/SHA256SUMS"
  diff <(printf '%s\n' "${files[@]}" | LC_ALL=C sort) <(find "$folder" -mindepth 1 -printf '%P\n' | LC_ALL=C sort) ||
    fail "Files are missing, or there are others"
  "$here/sign.sh" --check "$folder"
  "$here/sign.sh" --check "$folder" "$mac"
  # The installers read it, and update.sig does not cover all of these.
  (cd "$folder" && sha256sum Lux.exe Lux-Setup.exe lux-tty* "$mac.dmg" >SHA256SUMS)
  files+=(SHA256SUMS)

  # Left by a run that stopped half way.
  drafts=$(releases true)
  for id in $drafts; do gh api --method DELETE "$repository/releases/$id"; done

  # A draft until every file is there and right, so that nobody sees half of one.
  # Such as 1.0.0-beta.1 is never what GitHub shows as the latest.
  case $version in *-*) early=(--prerelease) latest=() ;; esac
  (cd "$folder" && gh release create "$tag" --draft "${early[@]}" --target "$GITHUB_SHA" --title "Lux $version" \
    --notes "Built from $GITHUB_SHA." "${files[@]}")
  id=$(releases true)
  [[ $id =~ ^[0-9]+$ ]] || fail "There is not exactly one draft of $tag"
  same "$id" "" "${files[@]}"
  gh release edit "$tag" --draft=false "${latest[@]}"
  say "Lux $version is out for Windows, Linux and Apple silicon"
}

intel() {
  local name=Lux-mac-intel id there commit notes
  [[ $1 == "$tag" ]] || fail "$1 is not the version in Cargo.toml, $version"
  "$here/sign.sh" --check "$folder" "$name"
  id=$(releases false)
  [[ $id =~ ^[0-9]+$ ]] || fail "$tag is not out"
  # On a line of its own, so that an error of GitHub's ends this here and doesn't look like no files.
  there=$(uploaded "$id" "$name.")
  # The signature comes last, so with it all are there.
  if [[ $there == *"$name.sig "* ]]; then
    [[ $there == *"$name.dmg "*"$name.toml "* ]] || fail "$tag has $name.sig without its other files. Delete it there first"
    say "$tag has its files for Intel Macs already. Nothing was changed"
    return
  fi
  commit=$(tagged)
  (cd "$folder" && gh release upload "$tag" "$name.dmg" "$name.toml" --clobber)
  same "$id" "$name." "$name.dmg" "$name.toml"
  # Lux looks for all three, so nobody is offered half of it.
  (cd "$folder" && gh release upload "$tag" "$name.sig" --clobber)
  # After a fix it can come from a later commit than the release, so the release says which one it is.
  if [[ $commit != "$GITHUB_SHA" ]]; then
    { notes=$(gh api "$repository/releases/$id" --jq '.body // ""') &&
      gh release edit "$tag" --notes "$notes"$'\n\n'"$name.dmg is built from $GITHUB_SHA."; } ||
      echo "::warning::Add to the notes of $tag by hand: $name.dmg is built from $GITHUB_SHA."
  fi
  say "Lux $version is out for Intel Macs"
}

case $what in
  release) release ;;
  intel) intel "$3" ;;
  *) fail "$what is neither release nor intel" ;;
esac
