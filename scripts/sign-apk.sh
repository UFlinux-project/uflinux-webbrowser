#!/bin/sh
# Sign native APKv3 browser assets and their detached signatures.
set -eu

scriptdir=$(cd -- "$(dirname -- "$0")/.." && pwd)
pubkey=${UFLINUX_APK_PUBKEY:-$scriptdir/keys/uflinux-2026.ec384.pub}
keys_dir=${KEYS_DIR:-/etc/apk/keys}
keyname=uflinux-2026.ec384
keydir=""
keyfile=${UFLINUX_APK_SIGNING_KEY_FILE:-}

cleanup() {
	# `if`, not `[ -n ... ] && rm`: as the last command of an EXIT trap the
	# test's own status would become the script's exit status.
	if [ -n "$keydir" ]; then
		rm -rf "$keydir"
	fi
}
trap cleanup EXIT INT TERM

load_key() {
	if [ -n "$keyfile" ]; then
		[ -f "$keyfile" ] || {
			echo "sign-apk: no key at $keyfile" >&2
			return 1
		}
		# abuild-sign cd's into the package directory before signing, so the
		# private key path has to be absolute.
		keyfile=$(readlink -f "$keyfile")
		return 0
	fi
	[ -n "${UFLINUX_APK_SIGNING_KEY:-}" ] || {
		echo "sign-apk: no signing key. Set UFLINUX_APK_SIGNING_KEY (PEM text)" >&2
		echo "        or UFLINUX_APK_SIGNING_KEY_FILE (path to a key)." >&2
		return 1
	}
	keydir=$(mktemp -d)
	chmod 700 "$keydir"
	# abuild-sign derives the stream name from the basename, so the names matter.
	keyfile="$keydir/$keyname"
	printf '%s\n' "$UFLINUX_APK_SIGNING_KEY" >"$keyfile"
	chmod 600 "$keyfile"
	openssl pkey -in "$keyfile" -pubout -out "$keydir/$keyname.pub" 2>/dev/null || {
		echo "sign-apk: UFLINUX_APK_SIGNING_KEY is not a readable PEM key" >&2
		return 1
	}
}

require_pubkey() {
	[ -f "$pubkey" ] || {
		echo "sign-apk: missing public key $pubkey" >&2
		return 1
	}
}

# A rotated-in RSA or P-256 key would still sign happily and then fail every
# client that trusts the published .pub, so check the curve and the pairing.
assert_key_type() {
	load_key
	require_pubkey
	described=$(openssl pkey -in "$keyfile" -text_pub -noout 2>/dev/null) || {
		echo "sign-apk: cannot read $keyfile" >&2
		return 1
	}
	case $described in
	*"ASN1 OID: secp384r1"*) ;;
	*)
		echo "sign-apk: signing key is not EC P-384 (secp384r1)." >&2
		echo "        apk resolves the key by filename, so the name is a promise." >&2
		return 1
		;;
	esac
	want=$(openssl pkey -in "$keyfile" -pubout 2>/dev/null |
		grep -v -- '-----' | tr -d '\n')
	have=$(grep -v -- '-----' "$pubkey" | tr -d '\n')
	if [ "$want" != "$have" ]; then
		echo "sign-apk: $pubkey does not match the private key" >&2
		return 1
	fi
}

sign_one() {
    apk adbsign --reset-signatures --allow-untrusted --compression zstd:9 --sign-key "$keyfile" "$1"
    verify_one "$1"
}

verify_one() {
    require_pubkey
    mkdir -p "$keys_dir"
    cp "$pubkey" "$keys_dir/$keyname.pub"
    apk --keys-dir "$keys_dir" verify "$1"
}

detach_sign() {
	file=$1
	[ -f "$file" ] || {
		echo "sign-apk: no such file: $file" >&2
		return 1
	}
	openssl dgst -sha384 -sign "$keyfile" -out "$file.sig" "$file"
	printf 'signed   %s.sig\n' "$file"
}

detach_verify() {
	file=$1
	# An if, not `A && B || { ... }': with the && chain, a missing $file.sig runs
	# the error branch for the right reason, but so would a $file whose own test
	# failed for any other reason, and `A && B || C' reads as if C were only about B.
	if [ ! -f "$file" ] || [ ! -f "$file.sig" ]; then
		echo "sign-apk: need $file and $file.sig" >&2
		return 1
	fi
	require_pubkey
	openssl dgst -sha384 -verify "$pubkey" -signature "$file.sig" "$file"
}

keygen() {
	out=${1:-$scriptdir/keys/$keyname}
	[ -e "$out" ] && {
		echo "sign-apk: $out already exists, refusing to overwrite" >&2
		return 1
	}
	openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-384 -out "$out"
	chmod 600 "$out"
	openssl pkey -in "$out" -pubout -out "$out.pub"
	echo "sign-apk: wrote $out (keep this private) and $out.pub (commit this one)" >&2
}

[ "$#" -ge 1 ] || {
	sed -n '3,38p' "$0" | sed 's/^# \{0,1\}//'
	exit 64
}

cmd=$1
shift
case $cmd in
sign)
	assert_key_type
	for apk in "$@"; do sign_one "$apk"; done
	;;
verify)
	for apk in "$@"; do verify_one "$apk"; done
	;;
detach)
	assert_key_type
	for f in "$@"; do detach_sign "$f"; done
	;;
verify-detach)
	for f in "$@"; do detach_verify "$f"; done
	;;
keygen)
	keygen "$@"
	;;
*)
	echo "sign-apk: unknown command '$cmd'" >&2
	exit 64
	;;
esac
