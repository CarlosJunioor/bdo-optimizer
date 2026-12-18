//! Is there a newer NVIDIA driver, and is it worth installing for this game?
//!
//! Read-only: asks NVIDIA's public driver list once at startup and links to the
//! release page. Nothing is downloaded or installed, and nothing about this PC
//! is sent.

use std::sync::mpsc::{channel, Receiver};

/// One Game Ready Driver from NVIDIA's list.
#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: String,
    pub url: String,
    /// The release notes name Black Desert.
    pub for_bdo: bool,
}

/// What the list says about the installed driver.
#[derive(Debug, PartialEq)]
pub enum Verdict<'a> {
    Latest,
    /// A newer one exists; `for_bdo` when any release since names the game.
    Newer {
        release: &'a Release,
        for_bdo: bool,
    },
}

/// The list, newest first. `None` until the answer is in, or when offline.
pub struct DriverCheck {
    rx: Receiver<Vec<Release>>,
    releases: Option<Vec<Release>>,
    started: bool,
}

// ponytail: the ids are RTX 5080 on Windows 11. Every RTX and GTX 16 card gets
// the same package; older cards are on a legacy branch and are skipped by
// `supported`. Look the ids up per card if NVIDIA ever splits them.
const LIST_URL: &str = "https://gfwsl.geforce.com/services_toolkit/services/com/nvidia/services/AjaxDriverService.php?func=DriverManualLookup&psfid=131&pfid=1066&osID=135&languageCode=1033&beta=0&isWHQL=0&dltype=-1&dch=1&upCRD=0&sort1=0&numberOfResults=20";

impl DriverCheck {
    /// Nothing is asked until [`Self::start`]: a PC without an NVIDIA card has
    /// no reason to contact NVIDIA.
    pub fn idle() -> Self {
        Self {
            rx: channel().1,
            releases: None,
            started: false,
        }
    }

    pub fn start(&mut self, ctx: egui::Context) {
        if self.started {
            return;
        }
        self.started = true;
        let (tx, rx) = channel();
        self.rx = rx;
        std::thread::spawn(move || {
            let out = crate::update::hidden("curl.exe")
                .args([
                    "-fsSL",
                    "--proto",
                    "=https",
                    "--proto-redir",
                    "=https",
                    "--max-filesize",
                    "2000000",
                    "--max-time",
                    "30",
                    LIST_URL,
                ])
                .output();
            if let Ok(out) = out {
                if out.status.success() {
                    let _ = tx.send(parse_list(&out.stdout));
                    ctx.request_repaint();
                }
            }
        });
    }

    pub fn poll(&mut self) {
        if let Ok(releases) = self.rx.try_recv() {
            self.releases = Some(releases);
        }
    }

    pub fn verdict(&self, installed: &str) -> Option<Verdict<'_>> {
        judge(self.releases.as_deref()?, installed)
    }
}

/// `621.47` from what Windows or the driver reports: `621.47` itself, or the
/// file version `32.0.16.2147`, whose last five digits are the same number.
pub fn installed_version(gpu: &bdo_hw::GpuInfo) -> Option<String> {
    let supported = gpu.name.contains("RTX") || gpu.name.contains("GTX 16");
    (gpu.vendor == bdo_hw::GpuVendor::Nvidia && supported)
        .then(|| marketing_version(&gpu.driver))?
}

fn marketing_version(reported: &str) -> Option<String> {
    let digits: String = reported.chars().filter(char::is_ascii_digit).collect();
    let last = digits.get(digits.len().checked_sub(5)?..)?;
    Some(format!("{}.{}", &last[..3], &last[3..]))
}

fn number(version: &str) -> Option<(u32, u32)> {
    let (major, minor) = version.split_once('.')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

fn judge<'a>(releases: &'a [Release], installed: &str) -> Option<Verdict<'a>> {
    let installed = number(installed)?;
    let newer = || {
        releases
            .iter()
            .filter(move |r| number(&r.version).is_some_and(|v| v > installed))
    };
    if releases.is_empty() {
        return None;
    }
    Some(match newer().max_by_key(|r| number(&r.version)) {
        None => Verdict::Latest,
        Some(release) => Verdict::Newer {
            release,
            for_bdo: newer().any(|r| r.for_bdo),
        },
    })
}

fn parse_list(body: &[u8]) -> Vec<Release> {
    let json: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
    json["IDS"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let info = &entry["downloadInfo"];
            let version = info["Version"].as_str()?;
            number(version)?;
            let url = info["DetailsURL"].as_str()?;
            // The app opens this link, so it has to be NVIDIA's own site.
            url.starts_with("https://www.nvidia.com/").then(|| Release {
                version: version.to_string(),
                url: url.to_string(),
                // The notes arrive percent-encoded.
                for_bdo: info["ReleaseNotes"]
                    .as_str()
                    .is_some_and(|notes| notes.replace("%20", " ").contains("Black Desert")),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r#"{"IDS":[
        {"downloadInfo":{"Version":"622.10","DetailsURL":"https://www.nvidia.com/a/","ReleaseNotes":"Other%20Game"}},
        {"downloadInfo":{"Version":"621.90","DetailsURL":"https://www.nvidia.com/b/","ReleaseNotes":"Fixes%20Black%20Desert%20stutter"}},
        {"downloadInfo":{"Version":"621.47","DetailsURL":"https://www.nvidia.com/c/","ReleaseNotes":""}},
        {"downloadInfo":{"Version":"999.99","DetailsURL":"https://example.com/","ReleaseNotes":""}}]}"#;

    #[test]
    fn newest_driver_is_judged_by_every_release_since_the_installed_one() {
        let list = parse_list(LIST.as_bytes());
        assert_eq!(list.len(), 3, "a link off NVIDIA's site is dropped");
        assert_eq!(judge(&list, "622.10"), Some(Verdict::Latest));
        let newer = |installed| match judge(&list, installed) {
            Some(Verdict::Newer { release, for_bdo }) => (release.version.as_str(), for_bdo),
            other => panic!("{other:?}"),
        };
        assert_eq!(newer("621.47"), ("622.10", true));
        assert_eq!(newer("621.90"), ("622.10", false));
        assert_eq!(judge(&[], "621.47"), None, "no answer is not up to date");
        assert!(parse_list(b"not json").is_empty());
    }

    #[test]
    fn both_version_spellings_are_read() {
        assert_eq!(
            marketing_version("NVIDIA / 621.47").as_deref(),
            Some("621.47")
        );
        assert_eq!(marketing_version("32.0.16.2147").as_deref(), Some("621.47"));
        assert_eq!(marketing_version("none"), None);
    }

    #[test]
    #[ignore = "asks NVIDIA and reads this PC"]
    fn live_driver_check() {
        let gpus = bdo_hw::detect_gpus();
        for gpu in &gpus {
            println!(
                "{} | {} | {:?}",
                gpu.name,
                gpu.driver,
                installed_version(gpu)
            );
        }
        let mut check = DriverCheck::idle();
        check.start(egui::Context::default());
        for _ in 0..40 {
            check.poll();
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        let installed = gpus.iter().find_map(installed_version).unwrap();
        println!("{:?}", check.verdict(&installed));
        println!("{:?}", check.verdict("617.14"));
    }
}
