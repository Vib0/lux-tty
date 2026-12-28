#!/bin/bash
# Signs an update: sign.sh <folder> [<name>], with the key in UPDATE_KEY as 64 hex digits. Without a name that is
# Lux.exe, by its update.toml. With one, such as Lux-mac-intel, it is <name>.dmg, by its <name>.toml.
# With --check as the first word it needs no key, and only looks whether the signature that is there is right.
# OpenSSL does it, so that nothing that was built, and nobody else's code, gets near the key.
set -euo pipefail
check=
if [[ ${1:-} == --check ]]; then check=1; shift; fi
folder=$1
case ${2:-} in
  "") program=Lux.exe manifest=update.toml signature=update.sig line="lux update 1" ;;
  # The signed line names the kind of Mac, so that this signature counts for nothing else (crates/update/src/release.rs).
  Lux-mac-apple-silicon | Lux-mac-intel) program=$2.dmg manifest=$2.toml signature=$2.sig line="lux update 1 $2" ;;
  *) echo "Not signed. $2 is no name of a program" >&2; exit 1 ;;
esac

# The other half of the key, as in crates/app/src/update.rs. Installed copies of Lux trust only this one.
owner=${UPDATE_OWNER:-f58f935cc2ad40b7b4636e02752d4a0d600653582449af2d171848098c3d16e6}

fail() {
  echo "${check:+$folder/$program: }Not signed. $1" >&2
  exit 1
}

bytes() { printf %s "${1^^}" | basenc --base16 -d; }
hex() { od -An -v -tx1 | tr -d ' \n'; }

# As DER, which for these keys is a fixed beginning and the 32 bytes.
private() { bytes "302e020100300506032b657004220420$seed"; }
public() { bytes "302a300506032b6570032100$owner"; }

if [[ -z $check ]]; then
  seed=$(tr -d '[:space:]' <<<"${UPDATE_KEY:-}")
  unset UPDATE_KEY
  [[ -n $seed ]] || fail "There is no secret UPDATE_KEY"
  [[ $seed =~ ^[0-9a-f]{64}$ ]] || fail "UPDATE_KEY is not 64 hex digits"

  [[ $(private | openssl pkey -inform DER -pubout -outform DER | tail -c 32 | hex) == "$owner" ]] ||
    fail "UPDATE_KEY is another key than the one Lux trusts"
fi

expected=$(printf 'size = %s\nsha256 = "%s"' "$(stat -c %s "$folder/$program")" \
  "$(sha256sum "$folder/$program" | cut -d ' ' -f 1)")
version=$(grep -m 1 '^version = ' "$(dirname "$0")/../Cargo.toml")
[[ $(head -n 1 "$folder/$manifest") == "$version" ]] || fail "$manifest has another version than Cargo.toml"
[[ $(tail -n +2 "$folder/$manifest") == "$expected" ]] || fail "$manifest is about another $program"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
{ echo "$line"; cat "$folder/$manifest"; } >"$work/message"
if [[ -n $check ]]; then
  bytes "$(<"$folder/$signature")" >"$work/signature"
else
  openssl pkeyutl -sign -rawin -in "$work/message" -keyform DER -inkey <(private) -out "$work/signature"
fi
openssl pkeyutl -verify -rawin -in "$work/message" -pubin -keyform DER -inkey <(public) -sigfile "$work/signature"
[[ -n $check ]] || hex <"$work/signature" >"$folder/$signature"
head -n 1 "$folder/$manifest"
