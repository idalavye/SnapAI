#!/bin/sh
# Sends one file (a zip or a dmg) to Apple's notary service and waits for the verdict. Fails, with Apple's log, unless
# it is accepted. Reads APPLE_ID, APPLE_APP_SPECIFIC_PASSWORD and APPLE_TEAM_ID from the environment.
set -eu
FILE=$1
for name in APPLE_ID APPLE_APP_SPECIFIC_PASSWORD APPLE_TEAM_ID; do
	eval "value=\${$name:-}"
	[ -n "$value" ] || { echo "notarize: $name is not set" >&2; exit 1; }
done
credentials() { printf '%s\n' --apple-id "$APPLE_ID" --password "$APPLE_APP_SPECIFIC_PASSWORD" --team-id "$APPLE_TEAM_ID"; }
RESULT=$(credentials | xargs xcrun notarytool submit "$FILE" --wait --output-format json)
STATUS=$(printf '%s' "$RESULT" | plutil -extract status raw -o - -)
ID=$(printf '%s' "$RESULT" | plutil -extract id raw -o - -)
echo "notarize: $(basename "$FILE") is $STATUS ($ID)" >&2
if [ "$STATUS" != "Accepted" ]; then
	credentials | xargs xcrun notarytool log "$ID" >&2 || true
	exit 1
fi
