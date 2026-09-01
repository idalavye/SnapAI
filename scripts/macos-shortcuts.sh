#!/bin/sh
# Disable (or restore) the built-in macOS screenshot shortcuts so SnapAI can own
#   Cmd+Shift+3 (screen), Cmd+Shift+4 (region), Cmd+Shift+5 (record), Cmd+Shift+6 (window).
# Usage: scripts/macos-shortcuts.sh disable | restore
#
# symbolichotkeys ids: 28 = save screen to file (Cmd+Shift+3), 29 = copy screen to clipboard,
#   30 = save area to file (Cmd+Shift+4), 31 = copy area to clipboard,
#   184 = Screenshot & recording options (Cmd+Shift+5), 181/182 = Touch Bar shots (Cmd+Shift+6).
set -e
case "$1" in
  disable) ENABLED=false ;;
  restore) ENABLED=true ;;
  *) echo "usage: $0 disable|restore" >&2; exit 2 ;;
esac
for id in 28 29 30 31 181 182 184; do
  defaults write com.apple.symbolichotkeys AppleSymbolicHotKeys -dict-add "$id" "<dict><key>enabled</key><$ENABLED/></dict>"
done
# Apply without logging out.
/System/Library/PrivateFrameworks/SystemAdministration.framework/Resources/activateSettings -u
echo "macOS screenshot shortcuts: enabled=$ENABLED (re-open apps that were already running if a shortcut still misbehaves)"
