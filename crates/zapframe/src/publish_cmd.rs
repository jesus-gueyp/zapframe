//! `zapframe publish-assist`: local pages per network (ADR 0004) and, with `--open`, a browser
//! on a temporary profile that is deleted when the browser closes. Nothing is automated on the
//! networks' sites: the user signs in, picks the file and pastes the texts.

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Command;
use zf_core::{Issue, Outcome, Reported};
use zf_social::publish::{self, Pages, PagesArgs};

pub struct PublishArgs<'a> {
    pub package: &'a Path,
    pub networks: &'a [String],
    pub open: bool,
}

#[derive(Debug, Serialize)]
pub struct Opened {
    pub browser: String,
    /// The temporary profile was removed after the browser closed.
    pub profile_deleted: bool,
}

#[derive(Debug, Serialize)]
pub struct PublishReport {
    #[serde(flatten)]
    pub pages: Pages,
    pub opened: Option<Opened>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    Chromium,
    Firefox,
}

fn family_of(path: &Path) -> Family {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_lowercase();
    if name.contains("firefox") {
        Family::Firefox
    } else {
        Family::Chromium
    }
}

/// Installed browsers that accept a profile folder: Chromium family first, then Firefox.
fn candidates() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    if cfg!(target_os = "macos") {
        for app in [
            "Google Chrome.app/Contents/MacOS/Google Chrome",
            "Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "Brave Browser.app/Contents/MacOS/Brave Browser",
            "Chromium.app/Contents/MacOS/Chromium",
            "Firefox.app/Contents/MacOS/firefox",
        ] {
            v.push(Path::new("/Applications").join(app));
        }
    } else if cfg!(windows) {
        for base in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(b) = std::env::var_os(base) {
                let b = PathBuf::from(b);
                v.push(b.join("Google/Chrome/Application/chrome.exe"));
                v.push(b.join("Microsoft/Edge/Application/msedge.exe"));
                v.push(b.join("Mozilla Firefox/firefox.exe"));
            }
        }
    } else if let Some(path) = std::env::var_os("PATH") {
        for name in [
            "google-chrome",
            "google-chrome-stable",
            "chromium",
            "chromium-browser",
            "microsoft-edge",
            "brave-browser",
            "firefox",
        ] {
            for dir in std::env::split_paths(&path) {
                v.push(dir.join(name));
            }
        }
    }
    v
}

fn find_browser() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("ZAPFRAME_BROWSER") {
        let p = PathBuf::from(p);
        return p.is_file().then_some(p);
    }
    candidates().into_iter().find(|p| p.is_file())
}

/// Open the index and every upload page in a browser on a fresh profile, wait for it to close,
/// then delete the profile.
fn open(pages: &Pages) -> Outcome<Opened> {
    let Some(browser) = find_browser() else {
        return Err(vec![Issue::new(
            "publish.browser_missing",
            "",
            "no Chrome, Edge, Brave, Chromium or Firefox found to open on a temporary profile",
            format!(
                "open {} in your browser by hand, or set ZAPFRAME_BROWSER to a Chromium or Firefox binary",
                pages.index.display()
            ),
        )]);
    };
    let profile = tempfile::Builder::new()
        .prefix("zapframe-publish-")
        .tempdir()
        .map_err(|e| {
            vec![Issue::new(
                "publish.io",
                "",
                format!("cannot create a temporary browser profile: {e}"),
                "check the temporary folder is writable",
            )]
        })?;
    let mut urls = vec![pages.index_url.clone()];
    urls.extend(pages.pages.iter().map(|p| p.upload_url.clone()));
    let mut cmd = Command::new(&browser);
    match family_of(&browser) {
        Family::Chromium => {
            cmd.arg(format!("--user-data-dir={}", profile.path().display()))
                .arg("--no-first-run")
                .arg("--no-default-browser-check")
                // Everything after `--` is a URL, never a switch.
                .arg("--");
        }
        Family::Firefox => {
            cmd.arg("-profile")
                .arg(profile.path())
                .arg("-no-remote")
                .arg("-new-instance");
        }
    }
    cmd.args(&urls);
    // Waits for the browser to close: the profile is deleted only after that.
    cmd.status().map_err(|e| {
        vec![Issue::new(
            "publish.browser_failed",
            browser.display().to_string(),
            format!("cannot start the browser: {e}"),
            format!("open {} by hand", pages.index.display()),
        )]
    })?;
    let path = profile.path().to_path_buf();
    let deleted = profile.close().is_ok() && !path.exists();
    Ok(Reported::clean(Opened {
        browser: browser.display().to_string(),
        profile_deleted: deleted,
    }))
}

pub fn publish_assist(a: PublishArgs<'_>) -> Outcome<PublishReport> {
    let r = publish::write_pages(&PagesArgs {
        package: a.package,
        networks: a.networks,
    })?;
    let mut warnings = r.warnings;
    let opened = if a.open {
        let o = open(&r.data)?;
        warnings.extend(o.warnings);
        if !o.data.profile_deleted {
            warnings.push(Issue::new(
                "publish.profile_left",
                "",
                "the temporary browser profile could not be deleted",
                "delete the zapframe-publish-* folder in your temporary folder",
            ));
        }
        Some(o.data)
    } else {
        None
    };
    Ok(Reported {
        data: PublishReport {
            pages: r.data,
            opened,
        },
        warnings,
    })
}

pub fn human(r: &PublishReport) -> String {
    let mut s = format!("pages: {}\n", r.pages.index.display());
    for p in &r.pages.pages {
        s.push_str(&format!(
            "  {:<16} upload {}  texts {}\n",
            p.id,
            p.upload_url,
            p.page.display()
        ));
    }
    if let Some(o) = &r.opened {
        s.push_str(&format!(
            "opened in {} on a temporary profile ({})\n",
            o.browser,
            if o.profile_deleted {
                "deleted"
            } else {
                "NOT deleted"
            }
        ));
    }
    s.trim_end().to_string()
}
