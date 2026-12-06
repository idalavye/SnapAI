//! Updates. SnapAI asks GitHub for the latest release, and "Update and Relaunch" downloads it, checks it, puts it in
//! place of the running app and opens it again. Everything here shells out to the macOS tools (`curl`, `shasum`,
//! `ditto`, `codesign`, `spctl`, `plutil`), so there is no HTTP or crypto code of our own to trust.
//!
//! What is sent: `GET api.github.com/repos/<REPO>/releases/latest`, unauthenticated, no identifier, no version number.
//! What is checked before anything is replaced: the zip's SHA-256 against the release's `SHA256SUMS.txt`, then the
//! unpacked app's signature, Developer ID authority, team (same as the running app), bundle id, notarization and
//! version.

use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};

pub const REPO: &str = "idalavye/SnapAI";
pub const BUNDLE_ID: &str = "dev.snapai.app";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const DAY_SECS: i64 = 24 * 60 * 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub notes: String,
    pub page_url: String,
    pub zip_url: String,
    pub sums_url: String,
}

// ---------- versions ----------

/// `1.2.3` (an optional leading `v`), nothing else: pre-release suffixes are not versions we offer.
pub fn parse_version(s: &str) -> Option<[u64; 3]> {
    let mut parts = s.strip_prefix('v').unwrap_or(s).split('.');
    let v = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    parts.next().is_none().then_some(v)
}

pub fn is_newer(candidate: &str, than: &str) -> bool {
    matches!((parse_version(candidate), parse_version(than)), (Some(a), Some(b)) if a > b)
}

// ---------- the release ----------

/// The release in GitHub's `releases/latest` answer, if it is usable.
/// Drafts, pre-releases, odd tags and releases without the zip and `SHA256SUMS.txt` are not usable.
pub fn parse_release(json: &str) -> Option<Release> {
    #[derive(Deserialize)]
    struct Asset {
        name: String,
        browser_download_url: String,
    }
    #[derive(Deserialize)]
    struct Raw {
        tag_name: String,
        #[serde(default)]
        draft: bool,
        #[serde(default)]
        prerelease: bool,
        #[serde(default)]
        body: Option<String>,
        #[serde(default)]
        html_url: String,
        #[serde(default)]
        assets: Vec<Asset>,
    }
    let raw: Raw = serde_json::from_str(json).ok()?;
    if raw.draft || raw.prerelease {
        return None;
    }
    let version = raw.tag_name.strip_prefix('v')?.to_string();
    parse_version(&version)?;
    let zip_name = format!("SnapAI-{version}-arm64.zip");
    let download = format!("https://github.com/{REPO}/releases/download/");
    let find = |name: &str| {
        raw.assets
            .iter()
            .find(|a| a.name == name && a.browser_download_url.starts_with(&download))
            .map(|a| a.browser_download_url.clone())
    };
    Some(Release {
        zip_url: find(&zip_name)?,
        sums_url: find("SHA256SUMS.txt")?,
        notes: notes_of(raw.body.as_deref().unwrap_or("")),
        page_url: raw.html_url,
        version,
    })
}

/// The part of a release body that we wrote: GitHub's generated "What's Changed" / "Full Changelog" follows it.
fn notes_of(body: &str) -> String {
    let mut out = Vec::new();
    for line in body.lines() {
        if line.starts_with("## What's Changed") || line.starts_with("**Full Changelog**") {
            break;
        }
        out.push(line);
    }
    out.join("\n").trim().to_string()
}

/// The hash on `file`'s line of a `shasum -a 256` listing.
pub fn hash_for(sums: &str, file: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, name) = line.split_once(char::is_whitespace)?;
        let name = name.trim().trim_start_matches('*');
        (name == file && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| hash.to_ascii_lowercase())
    })
}

fn curl(args: &[&str]) -> Result<Vec<u8>> {
    let out = Command::new("/usr/bin/curl")
        .args(["-fsSL", "--max-time", "300", "-H", "User-Agent: SnapAI", "-H", "Accept-Language: en"])
        .args(args)
        .output()
        .context("running curl")?;
    if !out.status.success() {
        bail!("download failed ({})", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(out.stdout)
}

/// Ask GitHub. `Ok(None)` when nothing newer than the running version is out.
pub fn check() -> Result<Option<Release>> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let body = curl(&["-H", "Accept: application/vnd.github+json", &url])?;
    let text = String::from_utf8(body).context("GitHub's answer is not text")?;
    Ok(parse_release(&text).filter(|r| is_newer(&r.version, CURRENT)))
}

// ---------- remembered state ----------

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct State {
    /// Unix seconds of the last check (a failed check counts).
    pub last_check: i64,
    /// A version we already told the user about.
    pub notified: Option<String>,
    /// The version that last ran: "What's new" shows once when it changes.
    pub last_seen: Option<String>,
}

impl State {
    fn path() -> PathBuf {
        crate::config::Config::path().with_file_name("update.json")
    }

    pub fn load() -> State {
        std::fs::read_to_string(Self::path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, text);
        }
    }

    /// Seconds until the next automatic check is due (0 = now).
    pub fn due_in(&self, now: i64) -> i64 {
        (self.last_check + DAY_SECS - now).max(0)
    }
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

// ---------- where we run from ----------

/// `…/SnapAI.app` when this process runs from an app bundle.
pub fn running_app() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let app = exe.parent()?.parent()?.parent()?;
    (app.extension()? == "app").then(|| app.to_path_buf())
}

/// The release app: in a bundle with our id, so development builds and `cargo run` never ask.
pub fn is_released_app() -> bool {
    running_app().is_some() && objc2_foundation::NSBundle::mainBundle().bundleIdentifier().is_some_and(|id| id.to_string() == BUNDLE_ID)
}

/// The `TeamIdentifier` of a signed app (`None` when ad hoc or self-signed).
pub fn team_id(app: &Path) -> Option<String> {
    let out = Command::new("/usr/bin/codesign").arg("-dvv").arg(app).output().ok()?;
    parse_team_id(&String::from_utf8_lossy(&out.stderr))
}

pub fn parse_team_id(codesign_output: &str) -> Option<String> {
    codesign_output
        .lines()
        .find_map(|l| l.strip_prefix("TeamIdentifier="))
        .map(str::trim)
        .filter(|t| !t.is_empty() && *t != "not set")
        .map(str::to_string)
}

/// Why this app cannot replace itself, or `None` when it can.
pub fn cannot_install() -> Option<String> {
    let Some(app) = running_app() else { return Some("SnapAI is not running from an app bundle".into()) };
    if app.to_string_lossy().contains("/AppTranslocation/") || app.starts_with("/Volumes") {
        return Some("SnapAI runs from the disk image; drag it to Applications first".into());
    }
    let parent = app.parent().unwrap_or(Path::new("/"));
    let c = std::ffi::CString::new(parent.to_string_lossy().as_bytes()).ok()?;
    if unsafe { libc::access(c.as_ptr(), libc::W_OK) } != 0 {
        return Some(format!("{} is not writable by you", parent.display()));
    }
    if team_id(&app).is_none() {
        return Some("this copy has no Developer ID signature (a development build)".into());
    }
    None
}

// ---------- installing ----------

fn run_ok(cmd: &mut Command, what: &str) -> Result<String> {
    let out = cmd.output().with_context(|| format!("running {what}"))?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if !out.status.success() {
        bail!("{what} failed: {}", text.trim());
    }
    Ok(text)
}

/// Refuse the unpacked app unless it is ours, signed by our team, notarized, and the version we were offered.
fn verify_new(new_app: &Path, version: &str, running_team: &str) -> Result<()> {
    run_ok(Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(new_app), "signature check")?;
    let details = run_ok(Command::new("/usr/bin/codesign").arg("-dvv").arg(new_app), "signature details")?;
    if !details.contains("Authority=Developer ID Application") {
        bail!("the new app is not signed with a Developer ID certificate");
    }
    if parse_team_id(&details).as_deref() != Some(running_team) {
        bail!("the new app is signed by a different team");
    }
    if !details.lines().any(|l| l.trim() == format!("Identifier={BUNDLE_ID}")) {
        bail!("the new app has a different bundle identifier");
    }
    let assessed = run_ok(Command::new("/usr/sbin/spctl").args(["--assess", "--type", "execute", "-vv"]).arg(new_app), "Gatekeeper check")?;
    if !assessed.contains("Notarized Developer ID") {
        bail!("the new app is not notarized");
    }
    let plist = new_app.join("Contents/Info.plist");
    let found = run_ok(
        Command::new("/usr/bin/plutil").args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-"]).arg(&plist),
        "version check",
    )?;
    if found.trim() != version || !is_newer(version, CURRENT) {
        bail!("the new app says it is version {}, not {version}", found.trim());
    }
    Ok(())
}

/// The swap, run by `sh` in a session of its own after SnapAI quits. Paths are arguments; nothing from the network is
/// in its text. It gives up after a minute and touches nothing.
const SWAP: &str = r#"
PID=$1; APP=$2; NEW=$3; STAGE=$4
i=0
while kill -0 "$PID" 2>/dev/null; do i=$((i+1)); [ "$i" -gt 120 ] && exit 0; sleep 0.5; done
mv "$APP" "$STAGE/old.app" || exit 0
if mv "$NEW" "$APP"; then rm -rf "$STAGE"; else mv "$STAGE/old.app" "$APP"; fi
open "$APP"
"#;

/// Download, check and stage `release`, then start the swap. The caller quits SnapAI afterwards.
/// Blocking: run it off the main thread.
pub fn install(release: &Release) -> Result<()> {
    if let Some(why) = cannot_install() {
        bail!("{why}");
    }
    let app = running_app().ok_or_else(|| anyhow!("no app bundle"))?;
    let team = team_id(&app).ok_or_else(|| anyhow!("no team identifier"))?;
    let parent = app.parent().ok_or_else(|| anyhow!("no parent folder"))?;

    let zip_name = format!("SnapAI-{}-arm64.zip", release.version);
    let sums = String::from_utf8(curl(&[&release.sums_url])?).context("SHA256SUMS.txt is not text")?;
    let want = hash_for(&sums, &zip_name).ok_or_else(|| anyhow!("{zip_name} is not in SHA256SUMS.txt"))?;

    // A private folder beside the installed app, so the swap is a rename on one volume.
    let stage = parent.join(format!(".snapai-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&stage);
    std::fs::DirBuilder::new().mode(0o700).create(&stage).context("making the staging folder")?;
    let result = (|| -> Result<PathBuf> {
        let zip = stage.join(&zip_name);
        curl(&["-o", &zip.to_string_lossy(), &release.zip_url])?;
        let got = run_ok(Command::new("/usr/bin/shasum").args(["-a", "256"]).arg(&zip), "checksum")?;
        if got.split_whitespace().next() != Some(want.as_str()) {
            bail!("the download does not match its checksum");
        }
        let unpacked = stage.join("unpacked");
        run_ok(Command::new("/usr/bin/ditto").args(["-x", "-k"]).arg(&zip).arg(&unpacked), "unpacking")?;
        let new_app = unpacked.join("SnapAI.app");
        verify_new(&new_app, &release.version, &team)?;
        Ok(new_app)
    })();
    let new_app = match result {
        Ok(p) => p,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&stage);
            return Err(e);
        }
    };

    Command::new("/bin/sh")
        .args(["-c", SWAP, "sh", &std::process::id().to_string()])
        .arg(&app)
        .arg(&new_app)
        .arg(&stage)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .context("starting the swap")?;
    Ok(())
}

/// Leftovers of an install that was interrupted: our own staging folders older than a day.
pub fn clean_leftovers() {
    let Some(parent) = running_app().and_then(|a| a.parent().map(Path::to_path_buf)) else { return };
    let Ok(entries) = std::fs::read_dir(parent) else { return };
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age.as_secs() as i64 > DAY_SECS);
        if old && entry.file_name().to_string_lossy().starts_with(".snapai-update-") {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

// ---------- What's new ----------

/// The bundled CHANGELOG's lines for `version`, for the toast after an update.
pub fn whats_new(version: &str) -> Option<String> {
    let path = running_app()?.join("Contents/Resources/CHANGELOG.md");
    let text = std::fs::read_to_string(path).ok()?;
    changelog_lines(&text, version)
}

pub fn changelog_lines(text: &str, version: &str) -> Option<String> {
    let mut in_section = false;
    let mut lines = Vec::new();
    for line in text.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            in_section = h.split(" - ").next() == Some(version);
        } else if in_section {
            if let Some(item) = line.strip_prefix("- ") {
                lines.push(item.trim().to_string());
            }
        }
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUMS: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  SnapAI-1.2.3-arm64.zip\n\
                        bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb  SnapAI-1.2.3-arm64.dmg\n";

    fn release_json(extra: &str) -> String {
        format!(
            r#"{{"tag_name":"v1.2.3","body":"- Faster.\n\n## What's Changed\n* x","html_url":"https://github.com/idalavye/SnapAI/releases/tag/v1.2.3",{extra}
            "assets":[
              {{"name":"SnapAI-1.2.3-arm64.zip","browser_download_url":"https://github.com/idalavye/SnapAI/releases/download/v1.2.3/SnapAI-1.2.3-arm64.zip"}},
              {{"name":"SHA256SUMS.txt","browser_download_url":"https://github.com/idalavye/SnapAI/releases/download/v1.2.3/SHA256SUMS.txt"}}]}}"#
        )
    }

    #[test]
    fn versions_order_numerically() {
        assert!(is_newer("0.1.10", "0.1.9"));
        assert!(is_newer("v1.0.0", "0.9.9"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(parse_version("1.2.3-beta").is_none());
        assert!(parse_version("1.2").is_none());
    }

    #[test]
    fn a_usable_release_is_parsed() {
        let r = parse_release(&release_json("")).unwrap();
        assert_eq!(r.version, "1.2.3");
        assert_eq!(r.notes, "- Faster.");
        assert!(r.zip_url.ends_with("SnapAI-1.2.3-arm64.zip"));
    }

    #[test]
    fn drafts_prereleases_and_foreign_urls_are_ignored() {
        assert!(parse_release(&release_json(r#""draft":true,"#)).is_none());
        assert!(parse_release(&release_json(r#""prerelease":true,"#)).is_none());
        let foreign = release_json("").replace("github.com/idalavye", "evil.example/idalavye");
        assert!(parse_release(&foreign).is_none());
        assert!(parse_release(&release_json("").replace("\"v1.2.3\"", "\"v1.2.3-beta\"")).is_none());
        assert!(parse_release("not json").is_none());
    }

    #[test]
    fn the_checksum_is_found_by_file_name() {
        assert_eq!(hash_for(SUMS, "SnapAI-1.2.3-arm64.zip").unwrap(), "a".repeat(64));
        assert!(hash_for(SUMS, "SnapAI-9.9.9-arm64.zip").is_none());
        assert!(hash_for("short  SnapAI-1.2.3-arm64.zip", "SnapAI-1.2.3-arm64.zip").is_none());
    }

    #[test]
    fn team_id_is_read_from_codesign_output() {
        assert_eq!(parse_team_id("Identifier=x\nTeamIdentifier=ABCDE12345\n").as_deref(), Some("ABCDE12345"));
        assert!(parse_team_id("TeamIdentifier=not set").is_none());
        assert!(parse_team_id("nothing").is_none());
    }

    #[test]
    fn changelog_lines_pick_one_version() {
        let text = "## Unreleased\n\n## 0.2.0 - 2026-01-02\n\n- B.\n- C.\n\n## 0.1.0 - 2026-01-01\n\n- A.\n";
        assert_eq!(changelog_lines(text, "0.2.0").unwrap(), "B.\nC.");
        assert!(changelog_lines(text, "0.3.0").is_none());
    }

    #[test]
    fn checks_are_due_once_a_day() {
        let s = State { last_check: 1000, ..Default::default() };
        assert_eq!(s.due_in(1000 + DAY_SECS), 0);
        assert_eq!(s.due_in(1000 + 10), DAY_SECS - 10);
    }
}
