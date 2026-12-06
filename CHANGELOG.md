# Changelog

What changed in SnapAI, for the person using it. The app shows this file under "What's new", and the release workflow
puts a version's section into its GitHub release.

Keep the shape: `## Unreleased` first, then one `## X.Y.Z - YYYY-MM-DD` section per version, newest first, with one
short `- ` line per change. `scripts/bump-version.mjs` turns Unreleased into the new version's section.

## Unreleased

## 0.1.0 - 2026-12-06

- Notifications have a close button (×) in the corner, so they can be dismissed at once without opening the capture.
- SnapAI tells you when a newer version is out (menu bar → Check for Updates…). "Update and Relaunch" downloads it, checks its signature and notarization, replaces the app and opens it again.
- Releases are signed with a Developer ID certificate and notarized, so macOS keeps the Screen Recording permission across updates.
