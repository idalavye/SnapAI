#!/usr/bin/env node
/**
 * SnapAI's version line. The version lives in Cargo.toml; scripts/package.sh stamps it into SnapAI.app.
 *
 *   node scripts/bump-version.mjs              decide and, when something changed, bump the patch number
 *   node scripts/bump-version.mjs --minor      bump the minor number instead (--major likewise)
 *   node scripts/bump-version.mjs --check      the same decision, writing nothing
 *
 * "Changed" is a path rule: any file under src/ or assets/, or Cargo.toml, since the last `v*` tag. No tag yet means
 * the first release, which ships the version already in Cargo.toml.
 *
 * A bump also turns CHANGELOG.md's "Unreleased" into the new version's section, and refuses when it is empty.
 * Prints `SNAPAI_RELEASE=<version>` or `SNAPAI_RELEASE=none`. Only `node:` modules.
 */
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { releaseUnreleased } from "./changelog.mjs";
import { cargoVersion } from "./release-guard.mjs";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const check = process.argv.includes("--check");
const prefix = check ? "(check) " : "";
const part = process.argv.includes("--major") ? 0 : process.argv.includes("--minor") ? 1 : 2;
const git = (...args) => execFileSync("git", args, { cwd: root, encoding: "utf8" }).trim();

export function nextVersion(version, which) {
	const numbers = version.split(".").map(Number);
	numbers[which] += 1;
	for (let i = which + 1; i < numbers.length; i += 1) numbers[i] = 0;
	return numbers.join(".");
}

function decide() {
	const tag = git("tag", "-l", "v*", "--sort=-v:refname").split("\n")[0];
	if (!tag) return { first: true, changed: true, tag: null };
	const files = git("diff", "--name-only", `${tag}..HEAD`, "--", "src", "assets", "Cargo.toml").split("\n").filter(Boolean);
	return { first: false, changed: files.length > 0, count: files.length, tag };
}

/** Rewrites the version in Cargo.toml's [package] table and the matching `snapai` entry of Cargo.lock. */
export function stamp(cargo, lock, from, to) {
	return {
		cargo: cargo.replace(/^(\[package\][^[]*?^version\s*=\s*")[^"]+(")/ms, `$1${to}$2`),
		lock: lock.replace(new RegExp(`(name = "snapai"\\nversion = ")${from.replace(/\./g, "\\.")}(")`), `$1${to}$2`),
	};
}

if (process.argv[1] && import.meta.url === new URL(`file://${process.argv[1]}`).href) {
	const cargoPath = join(root, "Cargo.toml");
	const lockPath = join(root, "Cargo.lock");
	const cargo = readFileSync(cargoPath, "utf8");
	const version = cargoVersion(cargo);
	const decision = decide();

	if (!decision.changed) {
		console.log(`${prefix}snapai: nothing changed since ${decision.tag}; no release`);
		console.log("SNAPAI_RELEASE=none");
		process.exit(0);
	}
	if (decision.first) {
		console.log(`${prefix}snapai: first release, at the version already in Cargo.toml: ${version}`);
		console.log(`SNAPAI_RELEASE=${version}`);
		console.log(`${prefix}Next: git tag v${version}, push main, then push the tag on its own.`);
		process.exit(0);
	}
	const next = nextVersion(version, part);
	const changelogPath = join(root, "CHANGELOG.md");
	let changelog;
	try {
		changelog = releaseUnreleased(readFileSync(changelogPath, "utf8"), next, new Date().toLocaleDateString("en-CA"));
	} catch (error) {
		console.error(`${prefix}snapai: ${error.message}`);
		process.exit(1);
	}
	console.log(`${prefix}snapai: ${version} → ${next} (${decision.count} file(s) changed since ${decision.tag})`);
	if (!check) {
		const stamped = stamp(cargo, readFileSync(lockPath, "utf8"), version, next);
		writeFileSync(cargoPath, stamped.cargo);
		writeFileSync(lockPath, stamped.lock);
		writeFileSync(changelogPath, changelog);
	}
	console.log(`SNAPAI_RELEASE=${next}`);
	console.log(`${prefix}Next: commit "chore: bump version to ${next}", git tag v${next}, push main, then push the tag on its own.`);
}
