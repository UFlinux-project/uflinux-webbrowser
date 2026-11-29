#!/bin/sh
# Sign a built .apk for the UFLinux repository, and sign the release assets.
#
# Two signatures, because they answer two different questions.
#
#   1. The in-package signature. apk v2 carries signature streams inside the gzip
#      container and `apk add` rejects an unsigned package. The stream types are
#      named RSA and RSA256, but the payload is whatever `openssl dgst -sign`
#      wrote, so - exactly as UFLinux's own builder.py does - we carry the EC
#      P-384 signature *inside* the RSA256 stream; apk-tools verifies it against
#      the .pub key in /etc/apk/keys. The digest covers the *compressed* control
#      stream byte for byte, which is why apk-control.py splices streams without
#      recompressing them. abuild's own throwaway signature is replaced, not
#      added to: a client reports UNTRUSTED for any signature whose key it does
#      not know.
#   2. The detached signature over the zstd release asset (`<asset>.sig`), plain
#      `openssl dgst -sha384 -sign`, so a third party can verify a download
#      without any apk tooling.
#
# abuild-sign is driven with -k/-p (not PACKAGER_PRIVKEY, which the abuild config
# files override), and the signature stream name comes from the public key's
# basename, so the key file *must* be named uflinux-webbrowser.ec384(.pub). The
# private key is never committed; CI supplies it as PEM text in the
# UFLINUX_APK_SIGNING_KEY secret and this script writes it to a 0600 temp file
# that is removed on exit.
#
# Usage:
#   sign-apk.sh sign    <file.apk>...      # rewrite the in-package signature
#   sign-apk.sh verify  <file.apk>...      # apk verify + assert our key signed it
#   sign-apk.sh detach  <file>...          # write <file>.sig
#   sign-apk.sh verify-detach <file>...    # check <file>.sig
#   sign-apk.sh keygen                     # create a keypair (development only)
#
# Env:
#   UFLINUX_APK_SIGNING_KEY       PEM private key text (preferred in CI)
#   UFLINUX_APK_SIGNING_KEY_FILE  path to the key, if the text is inconvenient
#   UFLINUX_APK_PUBKEY            defaults to keys/uflinux-webbrowser.ec384.pub
#   KEYS_DIR                      where verify looks for trusted keys; /etc/apk/keys

set -eu

scriptdir=$(cd -- "$(dirname -- "$0")/.." && pwd)
pubkey=${UFLINUX_APK_PUBKEY:-$scriptdir/keys/uflinux-webbrowser.ec384.pub}
keys_dir=${KEYS_DIR:-/etc/apk/keys}
keyname=uflinux-webbrowser.ec384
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
	apk=$1
	[ -f "$apk" ] || {
		echo "sign-apk: no such file: $apk" >&2
		return 1
	}
	dir=$(mktemp -d)
	chmod 700 "$dir"

	python3 "$scriptdir/scripts/apk-control.py" extract-control "$apk" "$dir/control.tar.gz"
	# abuild-sign rewrites control.tar.gz in place, adding .SIGN.RSA256.<keyname>.
	# The key is passed with -k/-p, not PACKAGER_PRIVKEY: abuild reads
	# /etc/abuild.conf and ~/.abuild/abuild.conf, and PACKAGER_PRIVKEY there
	# silently wins over the environment, which would sign with the builder's
	# throwaway key instead of the release key. -p is only used for its basename,
	# which names the signature stream.
	abuild-sign -q -t RSA256 -k "$keyfile" -p "$pubkey" "$dir/control.tar.gz"
	python3 "$scriptdir/scripts/apk-control.py" replace-control "$apk" "$dir/control.tar.gz"
	rm -rf "$dir"
	printf 'signed   %s\n' "$apk"
}

verify_one() {
	apk=$1
	[ -f "$apk" ] || {
		echo "sign-apk: no such file: $apk" >&2
		return 1
	}
	require_pubkey
	# apk resolves a trusted key by filename alone.
	mkdir -p "$keys_dir" 2>/dev/null || true
	if [ ! -w "$keys_dir" ]; then
		echo "sign-apk: $keys_dir not writable; set KEYS_DIR to a writable directory" >&2
		return 1
	fi
	[ -f "$keys_dir/$keyname.pub" ] || cp "$pubkey" "$keys_dir/$keyname.pub"
	apk verify --keys-dir "$keys_dir" "$apk" >/dev/null || {
		echo "sign-apk: apk verify failed for $apk" >&2
		return 1
	}
	# The stream is named after the key file, `.pub` suffix included.
	if ! python3 "$scriptdir/scripts/apk-control.py" list-signatures "$apk" |
		grep -qx ".SIGN.RSA256.$keyname.pub"; then
		echo "sign-apk: $apk was not signed with $keyname" >&2
		python3 "$scriptdir/scripts/apk-control.py" list-signatures "$apk" |
			sed 's/^/         /' >&2
		return 1
	fi
	printf 'verified %s\n' "$apk"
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
	[ -f "$file" ] && [ -f "$file.sig" ] || {
		echo "sign-apk: need $file and $file.sig" >&2
		return 1
	}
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
