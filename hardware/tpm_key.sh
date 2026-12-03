# The hardware key program for a machine with a TPM 2.0: keys the TPM holds, and secrets
# sealed to it. The same words as the Mac's (enclave_key.swift); a machine's routes file
# names it as its `helper`.
#
#   tpm-key make-key            -> {"handle": "<base64>", "public": "ecdsa-sha2-nistp256 <base64>"}
#   tpm-key public HANDLE_FILE                              -> the key's SSH public key line
#   tpm-key sign HANDLE_FILE    stdin: the bytes to sign    -> the signature, r||s, 64 bytes
#   tpm-key seal                stdin: the secret           -> the sealed box
#   tpm-key open SEALED_FILE                                -> the secret
#
# Nothing is kept in the TPM. Every key is made under a primary key that the TPM derives
# again, the same each time, from its owner seed; what a key or a box needs is in the file
# the caller names, wrapped by the TPM so that only this chip can use it. A handle is what
# `make-key` printed as "handle", in a file. `sign` is ECDSA with P-256 over the SHA-256 of
# the bytes given. Clearing the TPM changes the seed: handles and boxes made before are then
# useless, and what they held is issued again.
#
# A TPM seals only a small object, so a box holds a random key sealed by the TPM and the
# secret encrypted under it: AES-256 in counter mode, and an HMAC over what was encrypted
# that is checked before anything is opened.
#
# The user needs the TPM's device (group `tss`). Run by the package's wrapper, which
# provides tpm2-tools, openssl, jq and coreutils.
set -euo pipefail
export TPM2TOOLS_TCTI="${TPM2TOOLS_TCTI:-device:/dev/tpmrm0}"

fail() {
  echo "tpm-key: $*" >&2
  exit 1
}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
chmod 700 "$work"

# The primary key every other is made under: derived, not stored.
primary() {
  tpm2_createprimary --quiet -C o -g sha256 -G ecc -c "$work/primary.ctx" > /dev/null 2> "$work/error" \
    || fail "the TPM gave no primary key: $(tr '\n' ' ' < "$work/error")"
}

# The two parts tpm2-tools writes for an object, as one line of text and back.
pack() { jq -cn --arg pub "$(base64 -w0 "$1.pub")" --arg priv "$(base64 -w0 "$1.priv")" '{pub: $pub, priv: $priv}'; }
unpack() {
  jq -er .pub <<< "$1" | base64 -d > "$2.pub" 2> /dev/null || return 1
  jq -er .priv <<< "$1" | base64 -d > "$2.priv" 2> /dev/null || return 1
}

# Load the signing key a handle file names, as $work/sign.ctx.
load_key() {
  [[ -r "$1" ]] || fail "$1: cannot be read"
  local parts
  parts=$(tr -d '[:space:]' < "$1" | base64 -d 2> /dev/null) || fail "$1: not a handle"
  unpack "$parts" "$work/sign" || fail "$1: not a handle"
  primary
  tpm2_load --quiet -C "$work/primary.ctx" -u "$work/sign.pub" -r "$work/sign.priv" -c "$work/sign.ctx" \
    > /dev/null 2> "$work/error" || fail "$1: this TPM cannot use it: $(tr '\n' ' ' < "$work/error")"
}

hex() { od -An -v -tx1 | tr -d ' \n'; }
unhex() { basenc --base16 -d; }
# A string as SSH writes one: its length in four bytes, then it. Given and printed in hex.
ssh_string() { printf '%08x%s' "$((${#1} / 2))" "$1"; }

# The loaded key's SSH public key line.
public_line() {
  tpm2_readpublic --quiet -c "$work/sign.ctx" -f der -o "$work/sign.der" > /dev/null
  # The point is the last 65 bytes of the key as X.509 writes it: 04, X, Y.
  local point type curve
  point=$(tail -c 65 "$work/sign.der" | hex)
  [[ "$point" == 04* && ${#point} -eq 130 ]] || fail "the TPM's key is not a P-256 point"
  type=$(printf 'ecdsa-sha2-nistp256' | hex)
  curve=$(printf 'nistp256' | hex)
  printf 'ecdsa-sha2-nistp256 %s\n' \
    "$({ ssh_string "$type"; ssh_string "$curve"; ssh_string "$point"; } | tr 'a-f' 'A-F' | unhex | base64 -w0)"
}

# One of the two numbers of a signature as X.690 wrote it, as 32 bytes in hex.
number() {
  local n=${1#00}
  while ((${#n} < 64)); do n="00$n"; done
  ((${#n} == 64)) || fail "the TPM's signature holds a number that is not 32 bytes"
  printf '%s' "$n"
}

case "${1:-}" in
  make-key)
    [[ $# -eq 1 ]] || fail "usage: tpm-key make-key"
    primary
    tpm2_create --quiet -C "$work/primary.ctx" -G ecc256:ecdsa -u "$work/sign.pub" -r "$work/sign.priv" \
      > /dev/null 2> "$work/error" || fail "the TPM made no key: $(tr '\n' ' ' < "$work/error")"
    tpm2_load --quiet -C "$work/primary.ctx" -u "$work/sign.pub" -r "$work/sign.priv" -c "$work/sign.ctx" > /dev/null
    jq -cn --arg handle "$(pack "$work/sign" | base64 -w0)" --arg public "$(public_line)" \
      '{handle: $handle, public: $public}'
    ;;
  public)
    [[ $# -eq 2 ]] || fail "usage: tpm-key public HANDLE_FILE"
    load_key "$2"
    public_line
    ;;
  sign)
    [[ $# -eq 2 ]] || fail "usage: tpm-key sign HANDLE_FILE"
    load_key "$2"
    # The digest is made here and the TPM signs it: the bytes may be longer than a TPM takes.
    openssl dgst -sha256 -binary > "$work/digest"
    tpm2_sign --quiet -c "$work/sign.ctx" -g sha256 -s ecdsa -d -f plain -o "$work/signature" "$work/digest" \
      > /dev/null 2> "$work/error" || fail "the TPM did not sign: $(tr '\n' ' ' < "$work/error")"
    # As X.690 writes two numbers; given back as r then s, 32 bytes each.
    mapfile -t numbers < <(openssl asn1parse -inform DER -in "$work/signature" | sed -n 's/.*INTEGER *:\([0-9A-Fa-f]*\)$/\1/p')
    [[ ${#numbers[@]} -eq 2 ]] || fail "the TPM's signature is not two numbers"
    { number "${numbers[0]}"; number "${numbers[1]}"; } | tr 'a-f' 'A-F' | unhex
    ;;
  seal)
    [[ $# -eq 1 ]] || fail "usage: tpm-key seal"
    cat > "$work/secret"
    primary
    openssl rand 32 > "$work/key"
    tpm2_create --quiet -C "$work/primary.ctx" -i "$work/key" -u "$work/seal.pub" -r "$work/seal.priv" \
      > /dev/null 2> "$work/error" || fail "the TPM sealed nothing: $(tr '\n' ' ' < "$work/error")"
    # Two keys from the one: to encrypt, and to say nothing was changed.
    enc=$(printf 'enc' | openssl dgst -sha256 -mac HMAC -macopt "hexkey:$(hex < "$work/key")" -binary | hex)
    mac=$(printf 'mac' | openssl dgst -sha256 -mac HMAC -macopt "hexkey:$(hex < "$work/key")" -binary | hex)
    iv=$(openssl rand 16 | hex)
    openssl enc -aes-256-ctr -K "$enc" -iv "$iv" -in "$work/secret" -out "$work/data"
    tag=$({ printf '%s' "$iv" | tr 'a-f' 'A-F' | unhex; cat "$work/data"; } | openssl dgst -sha256 -mac HMAC -macopt "hexkey:$mac" -binary | hex)
    jq -cn --arg box TPSB1 --argjson key "$(pack "$work/seal")" --arg iv "$iv" --arg tag "$tag" \
      --arg data "$(base64 -w0 "$work/data")" '{box: $box, key: $key, iv: $iv, tag: $tag, data: $data}'
    ;;
  open)
    [[ $# -eq 2 ]] || fail "usage: tpm-key open SEALED_FILE"
    [[ -r "$2" ]] || fail "$2: cannot be read"
    [[ "$(jq -r '.box? // empty' "$2" 2> /dev/null)" == TPSB1 ]] || fail "$2: not a sealed box"
    unpack "$(jq -c .key "$2")" "$work/seal" || fail "$2: sealed box cut short"
    iv=$(jq -er .iv "$2") || fail "$2: sealed box cut short"
    tag=$(jq -er .tag "$2") || fail "$2: sealed box cut short"
    jq -er .data "$2" | base64 -d > "$work/data" 2> /dev/null || fail "$2: sealed box cut short"
    primary
    tpm2_load --quiet -C "$work/primary.ctx" -u "$work/seal.pub" -r "$work/seal.priv" -c "$work/seal.ctx" \
      > /dev/null 2> "$work/error" || fail "$2: this TPM cannot open it: $(tr '\n' ' ' < "$work/error")"
    tpm2_unseal --quiet -c "$work/seal.ctx" -o "$work/key" > /dev/null 2> "$work/error" \
      || fail "$2: this TPM cannot open it: $(tr '\n' ' ' < "$work/error")"
    enc=$(printf 'enc' | openssl dgst -sha256 -mac HMAC -macopt "hexkey:$(hex < "$work/key")" -binary | hex)
    mac=$(printf 'mac' | openssl dgst -sha256 -mac HMAC -macopt "hexkey:$(hex < "$work/key")" -binary | hex)
    found=$({ printf '%s' "$iv" | tr 'a-f' 'A-F' | unhex; cat "$work/data"; } | openssl dgst -sha256 -mac HMAC -macopt "hexkey:$mac" -binary | hex)
    [[ "$found" == "$tag" ]] || fail "$2: the sealed box was changed"
    openssl enc -d -aes-256-ctr -K "$enc" -iv "$iv" -in "$work/data"
    ;;
  *)
    fail "usage: tpm-key make-key | public HANDLE_FILE | sign HANDLE_FILE | seal | open SEALED_FILE"
    ;;
esac
