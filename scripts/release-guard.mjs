#!/usr/bin/env node
/**
 * Release guard. The release workflow runs it first, before anything is built:
 *
 *   node scripts/release-guard.mjs --tag "$GITHUB_REF_NAME" --require-secrets
 *
 * - The pushed tag must be `v<Cargo.toml version>`.
 * - CHANGELOG.md must say something about that version: it becomes the release's notes.
 * - With --require-secrets, every secret the release needs must be set (names only, never values).
 *
 * Only `node:` modules.
 */
import { readFileSync, realpathSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { notesFor } from "./changelog.mjs";

export const REQUIRED_SECRETS = ["CSC_LINK", "CSC_KEY_PASSWORD", "APPLE_ID", "APPLE_APP_SPECIFIC_PASSWORD", "APPLE_TEAM_ID"];

/** The package version from Cargo.toml's [package] table. */
export function cargoVersion(text) {
	const pkg = /^\[package\][^[]*?^version\s*=\s*"([^"]+)"/ms.exec(text);
	if (!pkg) throw new Error("no version in Cargo.toml's [package] table");
	return pkg[1];
}

export function checkTag(ref, version) {
	const expected = `v${version}`;
	if (ref === expected) return { ok: true };
	return { ok: false, message: `tag "${ref}" does not match Cargo.toml version ${version} (expected ${expected})` };
}

export function missingSecrets(env) {
	return REQUIRED_SECRETS.filter((name) => !(env[name] ?? "").trim());
}

function main(argv) {
	const tagAt = argv.indexOf("--tag");
	const ref = tagAt === -1 ? "" : (argv[tagAt + 1] ?? "");
	const here = dirname(fileURLToPath(import.meta.url));
	const version = cargoVersion(readFileSync(join(here, "..", "Cargo.toml"), "utf8"));

	const problems = [];
	const tag = checkTag(ref, version);
	if (!tag.ok) problems.push(tag.message);
	if (!notesFor(readFileSync(join(here, "..", "CHANGELOG.md"), "utf8"), version)) {
		problems.push(`CHANGELOG.md has no lines for version ${version}`);
	}
	if (argv.includes("--require-secrets")) {
		for (const name of missingSecrets(process.env)) problems.push(`secret ${name} is empty or not set`);
	}
	if (problems.length > 0) {
		for (const problem of problems) console.error(`release guard: ${problem}`);
		process.exit(1);
	}
	console.log(`release guard: ok (v${version})`);
}

if (process.argv[1] && realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))) {
	main(process.argv.slice(2));
}
