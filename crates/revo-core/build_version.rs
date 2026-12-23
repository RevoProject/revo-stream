// The version a build calls itself, shared by the build scripts of the
// interface and the engine (`include!`) and tested in `revo-core`.
//
// - `REVO_BUILD_VERSION`, which the release workflow sets
// - the tag of the commit, if nothing was changed since: `0.5.0`, `build-...`
// - otherwise `dev-` and the time of the build (UTC): `dev-20261012-1150`
//
// Packages need a number to compare, so their metadata keeps the Cargo version.

/// Makes the version available as `env!("REVO_BUILD_VERSION")`.
fn emit_build_version() {
    println!("cargo:rerun-if-env-changed=REVO_BUILD_VERSION");
    // Naming files replaces Cargo's own rule, which is the whole package.
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=../revo-core/src");
    println!("cargo:rerun-if-changed=../revo-core/build_version.rs");
    for name in ["HEAD", "logs/HEAD", "refs/tags"] {
        // A path that does not exist would run this script every time.
        if let Some(path) = git(&["rev-parse", "--git-path", name]) {
            if std::path::Path::new(&path).exists() {
                println!("cargo:rerun-if-changed={path}");
            }
        }
    }
    let version = std::env::var("REVO_BUILD_VERSION")
        .ok()
        .filter(|version| !version.trim().is_empty())
        .or_else(|| {
            let changes = git(&["status", "--porcelain", "--untracked-files=no"])?;
            let tags = git(&["tag", "--points-at", "HEAD"])?;
            changes.is_empty().then(|| pick_tag(&tags))?
        })
        .unwrap_or_else(|| {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
            dev_version(now.map(|time| time.as_secs()).unwrap_or(0))
        });
    println!("cargo:rustc-env=REVO_BUILD_VERSION={}", label(&version));
}

fn git(arguments: &[&str]) -> Option<String> {
    let output = std::process::Command::new("git")
        .args(arguments)
        .output()
        .ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    output.status.success().then(|| text.trim().to_string())
}

fn is_release(tag: &str) -> bool {
    let tag = tag.strip_prefix('v').unwrap_or(tag);
    tag.starts_with(|first: char| first.is_ascii_digit()) && tag.contains('.')
}

/// A release number wins over other tags of the same commit.
pub fn pick_tag(tags: &str) -> Option<String> {
    let release = tags.lines().rev().find(|tag| is_release(tag));
    release.or(tags.lines().last()).map(str::to_string)
}

/// Release numbers are shown with a "v", whether the tag has one or not.
pub fn label(version: &str) -> String {
    let version = version.trim();
    match is_release(version) && !version.starts_with('v') {
        true => format!("v{version}"),
        false => version.to_string(),
    }
}

pub fn dev_version(seconds: u64) -> String {
    // Days to a date in the Gregorian calendar, counted from 1 March of year 0
    // so that the leap day comes last.
    let days = seconds / 86_400 + 719_468;
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    let (hour, minute) = (seconds / 3_600 % 24, seconds / 60 % 60);
    format!("dev-{year:04}{month:02}{day:02}-{hour:02}{minute:02}")
}
