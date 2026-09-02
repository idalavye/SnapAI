#!/bin/sh
# Create a self-signed code-signing certificate "SnapAI Dev" in the login keychain.
# Ad-hoc signatures change on every build, which makes macOS forget the Screen Recording
# permission. A real (even self-signed) identity keeps it stable across rebuilds.
# Afterwards it clears the stale Screen Recording entry, rebuilds/installs SnapAI.app,
# launches it and opens the Screen Recording pane so you can grant it once.
# You will be asked for your macOS password once (to trust the certificate).
set -e
cd "$(dirname "$0")/.."
NAME="SnapAI Dev"
if security find-certificate -c "$NAME" >/dev/null 2>&1; then echo "certificate '$NAME' already exists"; else
TMP=$(mktemp -d)
cat > "$TMP/cfg" <<CFG
[req]
distinguished_name=dn
x509_extensions=ext
prompt=no
[dn]
CN=$NAME
[ext]
keyUsage=critical,digitalSignature
extendedKeyUsage=critical,codeSigning
basicConstraints=critical,CA:false
CFG
# Use the system LibreSSL: Homebrew OpenSSL 3 writes AES/PBKDF2 PKCS#12 files that
# `security import` rejects ("MAC verification failed").
OPENSSL=/usr/bin/openssl
$OPENSSL req -x509 -newkey rsa:2048 -nodes -days 3650 -config "$TMP/cfg" -keyout "$TMP/key.pem" -out "$TMP/cert.pem" 2>/dev/null
$OPENSSL pkcs12 -export -keypbe PBE-SHA1-3DES -certpbe PBE-SHA1-3DES -macalg sha1 -inkey "$TMP/key.pem" -in "$TMP/cert.pem" -out "$TMP/id.p12" -passout pass:snapai -name "$NAME"
security import "$TMP/id.p12" -k "$HOME/Library/Keychains/login.keychain-db" -P snapai -T /usr/bin/codesign
sudo security add-trusted-cert -d -r trustRoot -p codeSign -k /Library/Keychains/System.keychain "$TMP/cert.pem"
rm -rf "$TMP"
echo "created '$NAME'"
fi
pkill -x snapai 2>/dev/null || true
# Drop the permission entry that was bound to the old ad-hoc signature.
tccutil reset ScreenCapture dev.snapai.app || true
scripts/bundle.sh --install
open /Applications/SnapAI.app
open "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
echo "Now enable SnapAI in the Screen Recording list, then quit and reopen SnapAI (menu bar → Quit, or: snapai ctl quit && open -a SnapAI)."
