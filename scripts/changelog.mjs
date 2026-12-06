#!/usr/bin/env node
/**
 * CHANGELOG.md, the one source of release notes. The app reads the same shape (src/update.rs):
 *
 *   ## Unreleased
 *   ## 0.1.2 - 2026-12-02
 *   - one line per change
 *
 *   node scripts/changelog.mjs --notes 0.1.2     print that version's lines; the release workflow's release body
 *
 * Only `node:` modules.
 */
import { readFileSync, realpathSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const HEADING = /^## (Unreleased|\d+\.\d+\.\d+)(?: - (\d{4}-\d{2}-\d{2}))?\s*$/;

export function parseChangelog(text) {
	const sections = [];
	let current = null;
	for (const line of text.split(/\r?\n/)) {
		const heading = HEADING.exec(line);
		if (heading) {
			current = { version: heading[1], date: heading[2] ?? null, lines: [] };
			sections.push(current);
		} else if (line.startsWith("## ")) {
			current = null;
		} else if (current && line.startsWith("- ") && line.slice(2).trim()) {
			current.lines.push(line.slice(2).trim());
		}
	}
	return sections;
}

/** A version's lines as Markdown, or null when it has no section or the section says nothing. */
export function notesFor(text, version) {
	const section = parseChangelog(text).find((candidate) => candidate.version === version);
	return section?.lines.length ? section.lines.map((line) => `- ${line}`).join("\n") : null;
}

/** Turns Unreleased into `version`'s section and leaves an empty Unreleased above it. Throws when there is nothing to say. */
export function releaseUnreleased(text, version, date) {
	const sections = parseChangelog(text);
	if (sections.some((section) => section.version === version)) throw new Error(`CHANGELOG.md already has a ${version} section`);
	if (!sections.find((section) => section.version === "Unreleased")?.lines.length) {
		throw new Error('CHANGELOG.md has nothing under "## Unreleased"; write what changed, for the person using the app');
	}
	return text.replace(/^## Unreleased[ \t]*$/m, `## Unreleased\n\n## ${version} - ${date}`);
}

// Run directly, not imported. realpath: a macOS temp folder is a symlink.
if (process.argv[1] && realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))) {
	const at = process.argv.indexOf("--notes");
	const version = at === -1 ? "" : (process.argv[at + 1] ?? "");
	const file = join(dirname(fileURLToPath(import.meta.url)), "..", "CHANGELOG.md");
	const notes = notesFor(readFileSync(file, "utf8"), version);
	if (!notes) {
		console.error(`changelog: no lines for version "${version}" in CHANGELOG.md`);
		process.exit(1);
	}
	console.log(notes);
}
