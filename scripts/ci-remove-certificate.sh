#!/bin/sh
# Deletes the keychain scripts/ci-import-certificate.sh made, whatever happened in between.
security delete-keychain "${RUNNER_TEMP:?}/snapai-release.keychain-db" 2>/dev/null || true
rm -f "${RUNNER_TEMP:?}/snapai-release.p12"
