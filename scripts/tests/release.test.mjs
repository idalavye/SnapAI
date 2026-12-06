import assert from "node:assert/strict";
import test from "node:test";
import { notesFor, releaseUnreleased } from "../changelog.mjs";
import { nextVersion, stamp } from "../bump-version.mjs";
import { cargoVersion, checkTag, missingSecrets } from "../release-guard.mjs";

const CARGO = `[package]\nname = "snapai"\nversion = "0.1.0"\nedition = "2021"\n\n[dependencies]\nclap = { version = "4" }\n`;
const LOCK = `[[package]]\nname = "snapai"\nversion = "0.1.0"\ndependencies = []\n`;

test("cargoVersion reads the package version, not a dependency's", () => {
	assert.equal(cargoVersion(CARGO), "0.1.0");
});

test("stamp rewrites Cargo.toml and Cargo.lock only for snapai", () => {
	const out = stamp(CARGO, LOCK, "0.1.0", "0.1.1");
	assert.match(out.cargo, /version = "0.1.1"/);
	assert.match(out.cargo, /clap = \{ version = "4" \}/);
	assert.match(out.lock, /name = "snapai"\nversion = "0.1.1"/);
});

test("nextVersion bumps the chosen part", () => {
	assert.equal(nextVersion("0.1.9", 2), "0.1.10");
	assert.equal(nextVersion("0.1.9", 1), "0.2.0");
	assert.equal(nextVersion("0.1.9", 0), "1.0.0");
});

test("releaseUnreleased moves lines under the version and refuses when empty", () => {
	const text = "## Unreleased\n\n- Did a thing.\n\n## 0.1.0 - 2026-01-01\n\n- First.\n";
	const out = releaseUnreleased(text, "0.1.1", "2026-02-02");
	assert.equal(notesFor(out, "0.1.1"), "- Did a thing.");
	assert.throws(() => releaseUnreleased(out, "0.1.2", "2026-03-03"), /nothing under/);
});

test("the guard checks the tag and the secrets", () => {
	assert.equal(checkTag("v0.1.0", "0.1.0").ok, true);
	assert.equal(checkTag("v0.1.1", "0.1.0").ok, false);
	assert.deepEqual(missingSecrets({ CSC_LINK: "x" }).includes("CSC_LINK"), false);
	assert.equal(missingSecrets({}).length, 5);
});
