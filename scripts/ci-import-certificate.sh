#!/bin/sh
# For the release workflow only. Puts the Developer ID certificate from the CSC_LINK secret (a base64 .p12) into a
# keychain that exists for this one run, and prints the signing identity's name. scripts/ci-remove-certificate.sh
# throws the keychain away again.
set -eu
: "${CSC_LINK:?CSC_LINK is not set}" "${CSC_KEY_PASSWORD:?CSC_KEY_PASSWORD is not set}" "${RUNNER_TEMP:?run this on a GitHub runner}"
KEYCHAIN="$RUNNER_TEMP/snapai-release.keychain-db"
P12="$RUNNER_TEMP/snapai-release.p12"
PASS=$(uuidgen)
printf '%s' "$CSC_LINK" | base64 --decode > "$P12"
security create-keychain -p "$PASS" "$KEYCHAIN"
security set-keychain-settings -lut 21600 "$KEYCHAIN"
security unlock-keychain -p "$PASS" "$KEYCHAIN"
security import "$P12" -P "$CSC_KEY_PASSWORD" -A -t cert -f pkcs12 -k "$KEYCHAIN" >&2
rm -f "$P12"
security set-key-partition-list -S apple-tool:,apple: -k "$PASS" "$KEYCHAIN" >/dev/null
security list-keychains -d user -s "$KEYCHAIN" $(security list-keychains -d user | tr -d '"')
IDENTITY=$(security find-identity -v -p codesigning "$KEYCHAIN" | awk -F'"' '/Developer ID Application/ { print $2; exit }')
[ -n "$IDENTITY" ] || { echo "certificate: no Developer ID Application identity in CSC_LINK" >&2; exit 1; }
echo "$IDENTITY"
