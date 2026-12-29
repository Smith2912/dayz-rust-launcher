//! Opt-in GitHub Releases update checker. Only contacts api.github.com when
//! the user explicitly clicks "Check for updates". Never auto-downloads or runs anything.
use std::cmp::Ordering;
use std::io::Read;
use std::time::Duration;

pub const LATEST_API_URL: &str =
    "https://api.github.com/repos/Smith2912/dayz-rust-launcher/releases/latest";
pub const ALLOWED_URL_PREFIX: &str = "https://github.com/Smith2912/dayz-rust-launcher/releases/";
const MAX_RESPONSE_BYTES: u64 = 65_536;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub prerelease: Option<String>,
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.prerelease, &other.prerelease) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => a.cmp(b),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

pub fn parse_semver(raw: &str) -> Option<SemVer> {
    let s = raw
        .trim()
        .trim_start_matches(['v', 'V']);
    let (core, prerelease) = match s.split_once('-') {
        Some((c, p)) if !p.is_empty() => (c, Some(p.to_owned())),
        Some((_, _)) => return None,
        None => (s, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(SemVer {
        major,
        minor,
        patch,
        prerelease,
    })
}

pub fn is_valid_release_url(url: &str) -> bool {
    url.len() <= 256
        && url.starts_with(ALLOWED_URL_PREFIX)
        && !url.bytes().any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateCheck {
    UpToDate {
        current: String,
        latest: String,
    },
    Available {
        current: String,
        latest: String,
        url: String,
    },
    Error(String),
}

#[derive(serde::Deserialize)]
struct LatestRelease {
    tag_name: String,
    html_url: String,
}

pub fn check_latest(current: &str) -> UpdateCheck {
    let Some(cur_ver) = parse_semver(current) else {
        return UpdateCheck::Error("Invalid local version".into());
    };
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(8))
        .build();
    let resp = match agent
        .get(LATEST_API_URL)
        .set("User-Agent", &format!("dayz-launcher-rs/{current}"))
        .set("Accept", "application/vnd.github+json")
        .call()
    {
        Ok(r) => r,
        Err(e) => return UpdateCheck::Error(format!("Could not check GitHub: {e}")),
    };
    let mut body = String::new();
    if resp
        .into_reader()
        .take(MAX_RESPONSE_BYTES)
        .read_to_string(&mut body)
        .is_err()
    {
        return UpdateCheck::Error("Could not read GitHub release response".into());
    }
    let release: LatestRelease = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(_) => return UpdateCheck::Error("Unexpected GitHub release format".into()),
    };
    let Some(lat_ver) = parse_semver(&release.tag_name) else {
        return UpdateCheck::Error("Unrecognized latest release version".into());
    };
    if !is_valid_release_url(&release.html_url) {
        return UpdateCheck::Error("Rejected unexpected release URL".into());
    }
    let latest_clean = release.tag_name.trim().trim_start_matches(['v', 'V']).to_owned();
    if lat_ver > cur_ver {
        UpdateCheck::Available {
            current: current.to_owned(),
            latest: latest_clean,
            url: release.html_url,
        }
    } else {
        UpdateCheck::UpToDate {
            current: current.to_owned(),
            latest: latest_clean,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_parsing_and_ordering() {
        let a = parse_semver("v1.0.0-rc.1").expect("rc");
        let b = parse_semver("1.0.0").expect("stable");
        let c = parse_semver("V1.0.1").expect("patch");
        let d = parse_semver("1.1.0").expect("minor");
        assert!(a < b);
        assert!(b < c);
        assert!(c < d);
        assert_eq!(parse_semver("1.0"), None);
        assert_eq!(parse_semver("1.0.0.1"), None);
        assert_eq!(parse_semver("1.0.0-"), None);
    }

    #[test]
    fn validates_release_urls() {
        assert!(is_valid_release_url(
            "https://github.com/Smith2912/dayz-rust-launcher/releases/tag/v1.0.0"
        ));
        assert!(!is_valid_release_url(
            "http://github.com/Smith2912/dayz-rust-launcher/releases/tag/v1.0.0"
        ));
        assert!(!is_valid_release_url("https://evil.example/releases/tag/v1.0.0"));
        assert!(!is_valid_release_url(
            "https://github.com/Smith2912/dayz-rust-launcher/releases/tag/v1.0.0 foo"
        ));
        assert!(!is_valid_release_url(
            "https://github.com/Smith2912/dayz-rust-launcher/releases/tag/v1.0.0\n"
        ));
    }
}
