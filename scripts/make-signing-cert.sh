#!/bin/sh
# Create a self-signed code-signing certificate "SnapAI Dev" in the login keychain.
# Ad-hoc signatures change on every build, which makes macOS forget the Screen Recording
# permission. A real (even self-signed) identity keeps it stable across rebuilds.
# You will be asked for your macOS password once (to trust the certificate).
set -e
NAME="SnapAI Dev"
if security find-certificate -c "$NAME" >/dev/null 2>&1; then echo "certificate '$NAME' already exists"; exit 0; fi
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
openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -config "$TMP/cfg" -keyout "$TMP/key.pem" -out "$TMP/cert.pem" 2>/dev/null
openssl pkcs12 -export -inkey "$TMP/key.pem" -in "$TMP/cert.pem" -out "$TMP/id.p12" -passout pass:snapai -name "$NAME"
security import "$TMP/id.p12" -k "$HOME/Library/Keychains/login.keychain-db" -P snapai -T /usr/bin/codesign
sudo security add-trusted-cert -d -r trustRoot -p codeSign -k /Library/Keychains/System.keychain "$TMP/cert.pem"
rm -rf "$TMP"
echo "created '$NAME'. Rebuild with scripts/bundle.sh --install; grant Screen Recording once."
