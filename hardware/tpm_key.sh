# shellcheck shell=bash
# (It has no first line naming its shell: the flake builds it into a program that does.)
#
# The hardware key program for a machine with a TPM 2.0: keys the TPM holds, and secrets
# sealed to it. The same words as the Mac's (enclave_key.swift); a machine's routes file
# names it as its `helper`.
#
#   tpm-key make-key            -> {"handle": "<base64>", "public": "ecdsa-sha2-nistp256 <base64>"}
#   tpm-key make-key mldsa65    -> {"handle": "mldsa65:<base64>", "public": "mldsa65 <base64>"}
#   tpm-key public HANDLE_FILE                              -> the key's SSH public key line
#   tpm-key sign HANDLE_FILE [REASON]  stdin: the bytes     -> the signature, r||s, 64 bytes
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
# A TPM 2.0 has no post-quantum signature, so a key made as `mldsa65` (ML-DSA-65, FIPS 204)
# is not one the TPM holds: OpenSSL makes it, and its handle is the key in a sealed box (as
# `seal` makes one) with its public half beside it. `sign` opens the box for the one
# signature, the ML-DSA signature of the bytes themselves, 3309 bytes. On the disk and in
# its backups such a key is as a sealed secret is; while it signs, what runs as this user
# could read it, which a key the TPM holds never allows.
#
# A TPM seals only a small object, so a box holds a random key sealed by the TPM and the
# secret encrypted under it: AES-256 in counter mode, and an HMAC over what was encrypted
# that is checked before anything is opened.
#
# The tools read and write files, so what is opened is in a file for that long: in memory,
# in the folder a session has for its user (XDG_RUNTIME_DIR) or else in /dev/shm. With
# neither there in memory nothing is done. The system may still move memory to its swap
# space.
#
# The user needs the TPM's device (group `tss`). Run by the package's wrapper, which
# provides tpm2-tools, openssl, jq and coreutils.
set -euo pipefail
export TPM2TOOLS_TCTI="${TPM2TOOLS_TCTI:-device:/dev/tpmrm0}"

fail() {
  echo "tpm-key: $*" >&2
  exit 1
}

# The first of the places named that is a folder the kernel keeps in memory.
in_memory() {
  local place
  for place in "$@"; do
    [[ "$place" == /* && -d "$place" ]] || continue
    case "$(stat -f -c %T "$place" 2> /dev/null)" in
      tmpfs | ramfs) printf '%s' "$place" && return ;;
    esac
  done
  fail "a key or a secret is opened only in memory, and neither XDG_RUNTIME_DIR nor /dev/shm is a folder there (tmpfs)"
}
place=$(in_memory "${XDG_RUNTIME_DIR:-}" /dev/shm)
work=$(mktemp -d "$place/provable-tpm-key.XXXXXXXXXX")
trap 'rm -rf "$work"' EXIT
# Where the shell itself writes what it gives a command as its input.
export TMPDIR="$work"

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
    "$({
      ssh_string "$type"
      ssh_string "$curve"
      ssh_string "$point"
    } | tr 'a-f' 'A-F' | unhex | base64 -w0)"
}

# One of the two numbers of a signature as X.690 wrote it, as 32 bytes in hex.
number() {
  local n=${1#00}
  while ((${#n} < 64)); do n="00$n"; done
  ((${#n} == 64)) || fail "the TPM's signature holds a number that is not 32 bytes"
  printf '%s' "$n"
}

# The secret in $work/secret, sealed: the box, printed.
seal_secret() {
  local enc mac iv tag
  primary
  openssl rand 32 > "$work/key"
  tpm2_create --quiet -C "$work/primary.ctx" -i "$work/key" -u "$work/seal.pub" -r "$work/seal.priv" \
    > /dev/null 2> "$work/error" || fail "the TPM sealed nothing: $(tr '\n' ' ' < "$work/error")"
  # Two keys from the one: to encrypt, and to say nothing was changed.
  enc=$(printf 'enc' | openssl dgst -sha256 -mac HMAC -macopt "hexkey:$(hex < "$work/key")" -binary | hex)
  mac=$(printf 'mac' | openssl dgst -sha256 -mac HMAC -macopt "hexkey:$(hex < "$work/key")" -binary | hex)
  iv=$(openssl rand 16 | hex)
  openssl enc -aes-256-ctr -K "$enc" -iv "$iv" -in "$work/secret" -out "$work/data"
  tag=$({
    printf '%s' "$iv" | tr 'a-f' 'A-F' | unhex
    cat "$work/data"
  } | openssl dgst -sha256 -mac HMAC -macopt "hexkey:$mac" -binary | hex)
  jq -cn --arg box TPSB1 --argjson key "$(pack "$work/seal")" --arg iv "$iv" --arg tag "$tag" \
    --arg data "$(base64 -w0 "$work/data")" '{box: $box, key: $key, iv: $iv, tag: $tag, data: $data}'
}

# The secret the sealed box $1 holds, printed.
open_box() {
  local enc mac iv tag found
  [[ -r "$1" ]] || fail "$1: cannot be read"
  [[ "$(jq -r '.box? // empty' "$1" 2> /dev/null)" == TPSB1 ]] || fail "$1: not a sealed box"
  unpack "$(jq -c .key "$1")" "$work/seal" || fail "$1: sealed box cut short"
  iv=$(jq -er .iv "$1") || fail "$1: sealed box cut short"
  tag=$(jq -er .tag "$1") || fail "$1: sealed box cut short"
  jq -er .data "$1" | base64 -d > "$work/data" 2> /dev/null || fail "$1: sealed box cut short"
  primary
  tpm2_load --quiet -C "$work/primary.ctx" -u "$work/seal.pub" -r "$work/seal.priv" -c "$work/seal.ctx" \
    > /dev/null 2> "$work/error" || fail "$1: this TPM cannot open it: $(tr '\n' ' ' < "$work/error")"
  tpm2_unseal --quiet -c "$work/seal.ctx" -o "$work/key" > /dev/null 2> "$work/error" \
    || fail "$1: this TPM cannot open it: $(tr '\n' ' ' < "$work/error")"
  enc=$(printf 'enc' | openssl dgst -sha256 -mac HMAC -macopt "hexkey:$(hex < "$work/key")" -binary | hex)
  mac=$(printf 'mac' | openssl dgst -sha256 -mac HMAC -macopt "hexkey:$(hex < "$work/key")" -binary | hex)
  found=$({
    printf '%s' "$iv" | tr 'a-f' 'A-F' | unhex
    cat "$work/data"
  } | openssl dgst -sha256 -mac HMAC -macopt "hexkey:$mac" -binary | hex)
  [[ "$found" == "$tag" ]] || fail "$1: the sealed box was changed"
  openssl enc -d -aes-256-ctr -K "$enc" -iv "$iv" -in "$work/data"
}

# Whether the handle file $1 says it names a post-quantum key; then its parts (the public
# half, the sealed box of the key) are in $work/pq.json.
post_quantum() {
  [[ -r "$1" ]] || fail "$1: cannot be read"
  local text
  text=$(tr -d '[:space:]' < "$1")
  [[ "$text" == mldsa65:* ]] || return 1
  printf '%s' "${text#mldsa65:}" | base64 -d > "$work/pq.json" 2> /dev/null || fail "$1: not a handle"
  jq -e 'has("public") and has("box")' "$work/pq.json" > /dev/null 2>&1 || fail "$1: not a handle"
}

case "${1:-}" in
  make-key)
    if [[ $# -eq 2 && "$2" == mldsa65 ]]; then
      openssl genpkey -algorithm ML-DSA-65 -out "$work/secret" 2> "$work/error" \
        || fail "OpenSSL made no ML-DSA-65 key (it knows the algorithm from 3.5): $(tr '\n' ' ' < "$work/error")"
      public=$(openssl pkey -in "$work/secret" -pubout -outform DER | tail -c 1952 | base64 -w0)
      box=$(seal_secret)
      handle=$(jq -cn --arg public "$public" --argjson box "$box" '{public: $public, box: $box}' | base64 -w0)
      jq -cn --arg handle "mldsa65:$handle" --arg public "mldsa65 $public" '{handle: $handle, public: $public}'
      exit 0
    fi
    [[ $# -eq 3 && "$3" == presence ]] \
      && fail "this machine's TPM makes no key that asks for its holder's presence at each signature"
    [[ $# -eq 1 ]] || fail "usage: tpm-key make-key [mldsa65]"
    primary
    tpm2_create --quiet -C "$work/primary.ctx" -G ecc256:ecdsa -u "$work/sign.pub" -r "$work/sign.priv" \
      > /dev/null 2> "$work/error" || fail "the TPM made no key: $(tr '\n' ' ' < "$work/error")"
    tpm2_load --quiet -C "$work/primary.ctx" -u "$work/sign.pub" -r "$work/sign.priv" -c "$work/sign.ctx" > /dev/null
    jq -cn --arg handle "$(pack "$work/sign" | base64 -w0)" --arg public "$(public_line)" \
      '{handle: $handle, public: $public}'
    ;;
  public)
    [[ $# -eq 2 ]] || fail "usage: tpm-key public HANDLE_FILE"
    if post_quantum "$2"; then
      printf 'mldsa65 %s\n' "$(jq -r .public "$work/pq.json")"
      exit 0
    fi
    load_key "$2"
    public_line
    ;;
  sign)
    # A third word is what a key that asks for presence would say to its holder; no key of
    # this program's asks, so it is not used.
    [[ $# -eq 2 || $# -eq 3 ]] || fail "usage: tpm-key sign HANDLE_FILE [REASON]"
    if post_quantum "$2"; then
      # The key is opened for this one signature, of the bytes themselves.
      cat > "$work/message"
      jq -c .box "$work/pq.json" > "$work/pq.box"
      open_box "$work/pq.box" > "$work/pq.pem"
      openssl pkeyutl -sign -inkey "$work/pq.pem" -rawin -in "$work/message" 2> "$work/error" \
        || fail "OpenSSL did not sign: $(tr '\n' ' ' < "$work/error")"
      exit 0
    fi
    load_key "$2"
    # The digest is made here and the TPM signs it: the bytes may be longer than a TPM takes.
    openssl dgst -sha256 -binary > "$work/digest"
    tpm2_sign --quiet -c "$work/sign.ctx" -g sha256 -s ecdsa -d -f plain -o "$work/signature" "$work/digest" \
      > /dev/null 2> "$work/error" || fail "the TPM did not sign: $(tr '\n' ' ' < "$work/error")"
    # As X.690 writes two numbers; given back as r then s, 32 bytes each.
    mapfile -t numbers < <(openssl asn1parse -inform DER -in "$work/signature" | sed -n 's/.*INTEGER *:\([0-9A-Fa-f]*\)$/\1/p')
    [[ ${#numbers[@]} -eq 2 ]] || fail "the TPM's signature is not two numbers"
    {
      number "${numbers[0]}"
      number "${numbers[1]}"
    } | tr 'a-f' 'A-F' | unhex
    ;;
  seal)
    [[ $# -eq 1 ]] || fail "usage: tpm-key seal"
    cat > "$work/secret"
    seal_secret
    ;;
  open)
    [[ $# -eq 2 ]] || fail "usage: tpm-key open SEALED_FILE"
    open_box "$2"
    ;;
  *)
    fail "usage: tpm-key make-key [mldsa65] | public HANDLE_FILE | sign HANDLE_FILE | seal | open SEALED_FILE"
    ;;
esac
