//! The UniFi OS Server builds this release knows, each with the address,
//! size and SHA-256 of its installer, and the choice of build from the
//! container's settings: UOS_VERSION picks a known build, or
//! UOS_INSTALLER_URL names one on Ubiquiti's download servers that the
//! catalog does not list. Such a build is checked against
//! UOS_INSTALLER_SHA256 when it is given, or else against the .sha256sum
//! file Ubiquiti serves beside every installer.

use serde::Deserialize;

use crate::error::{Context, Error, Result};

const CATALOG: &str = include_str!("../catalog/uos.json");

/// Hosts an installer may be downloaded from.
const UBIQUITI_HOSTS: [&str; 3] = ["fw-download.ubnt.com", "fw-download.ui.com", "dl.ui.com"];

#[derive(Debug, Clone, Deserialize)]
pub struct Build {
    pub version: String,
    pub channel: String,
    pub platform: String,
    pub url: String,
    pub size: Option<u64>,
    /// None when the hash is to be read from `<url>.sha256sum`.
    pub sha256: Option<String>,
    /// The version of the UniFi Network the build bundles, where its
    /// installer records it.
    pub network: Option<String>,
}

/// The oldest version the catalog offers, and the advisory that sets it.
#[derive(Debug, Deserialize)]
struct Floor {
    version: String,
    reason: String,
}

#[derive(Debug, Deserialize)]
struct Catalog {
    floor: Floor,
    builds: Vec<Build>,
}

fn catalog() -> Result<Catalog> {
    serde_json::from_str(CATALOG).context(|| "the built-in catalog".to_string())
}

/// Why `version` should not be installed, when it is below the built-in
/// catalog's floor.
pub fn below_floor(version: &str) -> Result<Option<String>> {
    below(&catalog()?.floor, version)
}

/// Why `version` should not be installed, when it is below `floor`.
fn below(floor: &Floor, version: &str) -> Result<Option<String>> {
    if version_key(version)? < version_key(&floor.version)? {
        Ok(Some(format!(
            "UniFi OS Server {version} is below {}: {}",
            floor.version, floor.reason
        )))
    } else {
        Ok(None)
    }
}

/// A version's numbers, for ordering 5.1.9 below 5.1.42.
pub fn version_key(version: &str) -> Result<Vec<u64>> {
    version
        .split('.')
        .map(|part| part.parse::<u64>().context(|| format!("version {version}")))
        .collect()
}

/// The numbers of a UniFi Network version such as 10.6.109-36013-1, up to its
/// first hyphen.
pub fn network_key(version: &str) -> Result<Vec<u64>> {
    let release = version.split_once('-').map_or(version, |(head, _)| head);
    version_key(release).context(|| format!("UniFi Network version {version}"))
}

/// The newest of `builds`, by version number.
fn newest<'a>(builds: impl Iterator<Item = &'a Build>) -> Result<Option<&'a Build>> {
    let mut best: Option<(&Build, Vec<u64>)> = None;
    for build in builds {
        let key = version_key(&build.version)?;
        if best.as_ref().is_none_or(|(_, top)| key > *top) {
            best = Some((build, key));
        }
    }
    Ok(best.map(|(build, _)| build))
}

/// Ubiquiti's name for the platform this binary was built for.
pub fn platform() -> Result<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => Ok("linux-x64"),
        "aarch64" => Ok("linux-arm64"),
        other => Err(Error::new(format!(
            "UniFi OS Server has no build for {other}"
        ))),
    }
}

pub fn is_sha256(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The host part of an https URL: everything before the first `/`, `?` or
/// `#` after the scheme. A URL with credentials or a port is refused.
fn https_host(url: &str) -> Result<&str> {
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| Error::new(format!("{url} is not an https address")))?;
    let host = match rest.find(['/', '?', '#']) {
        Some(end) => &rest[..end],
        None => rest,
    };
    if host.is_empty() || host.contains(['@', ':']) {
        return Err(Error::new(format!("{url} names no plain host")));
    }
    Ok(host)
}

/// Refuses an address that is not https on one of Ubiquiti's download servers.
pub fn check_address(url: &str) -> Result<()> {
    let host = https_host(url)?;
    if UBIQUITI_HOSTS.contains(&host) {
        Ok(())
    } else {
        Err(Error::new(format!(
            "{host} is not one of Ubiquiti's download servers ({})",
            UBIQUITI_HOSTS.join(", ")
        )))
    }
}

/// The build the settings name. `version` is UOS_VERSION: `latest`,
/// `live`, `stable` or an exact version, and only an exact one also gives
/// the version of the installer at `url`. `live` chooses here as `latest`
/// does; the start looks Ubiquiti's release posts up beside it. `url`,
/// `sha256` and `size` are UOS_INSTALLER_URL, UOS_INSTALLER_SHA256 and
/// UOS_INSTALLER_SIZE.
pub fn choose(
    version: Option<&str>,
    url: Option<&str>,
    sha256: Option<&str>,
    size: Option<&str>,
) -> Result<Build> {
    let platform = platform()?;
    let exact = match version {
        None | Some("latest" | "live" | "stable") => None,
        Some(exact) => {
            version_key(exact).context(|| {
                "UOS_VERSION is latest, live, stable or a version such as 5.1.42".to_string()
            })?;
            Some(exact)
        }
    };
    if let Some(url) = url {
        check_address(url)?;
        let sha256 = match sha256 {
            Some(hash) => {
                let hash = hash.trim().to_ascii_lowercase();
                if !is_sha256(&hash) {
                    return Err(Error::new(
                        "UOS_INSTALLER_SHA256 is not 64 hexadecimal digits",
                    ));
                }
                Some(hash)
            }
            None => None,
        };
        let size = match size {
            Some(text) => Some(
                text.parse::<u64>()
                    .context(|| format!("UOS_INSTALLER_SIZE {text:?}"))?,
            ),
            None => None,
        };
        let version = match exact {
            Some(exact) => exact.to_string(),
            None => "given by address".to_string(),
        };
        return Ok(Build {
            version,
            channel: "given by address".to_string(),
            platform: platform.to_string(),
            url: url.to_string(),
            size,
            sha256,
            network: None,
        });
    }
    choose_in(&catalog()?, platform, version, exact)
}

/// The build `version` names among `catalog`'s builds for `platform`, at
/// or above the floor. `exact` is `version` when it is an exact version.
fn choose_in(
    catalog: &Catalog,
    platform: &str,
    version: Option<&str>,
    exact: Option<&str>,
) -> Result<Build> {
    let floor = version_key(&catalog.floor.version)?;
    let mut here = Vec::new();
    for build in catalog.builds.iter().filter(|b| b.platform == platform) {
        if version_key(&build.version)? >= floor {
            here.push(build);
        }
    }
    let found = match exact {
        Some(exact) => {
            if let Some(reason) = below(&catalog.floor, exact)? {
                return Err(Error::new(reason));
            }
            here.iter().copied().find(|b| b.version == exact)
        }
        None if version == Some("stable") => {
            newest(here.iter().copied().filter(|b| b.channel == "official"))?
        }
        None => newest(here.iter().copied())?,
    };
    if let Some(build) = found {
        return Ok(build.clone());
    }
    let wanted = if let Some(exact) = exact {
        format!("UniFi OS Server {exact}")
    } else if version == Some("stable") {
        "official UniFi OS Server".to_string()
    } else {
        "UniFi OS Server".to_string()
    };
    let known: Vec<&str> = catalog
        .builds
        .iter()
        .filter(|b| b.platform == platform)
        .map(|b| b.version.as_str())
        .collect();
    Err(Error::new(format!(
        "no {wanted} for {platform} is known; known: {}; or give UOS_INSTALLER_URL",
        known.join(", ")
    )))
}

/// Whether `build` belongs to the channel UOS_VERSION names: any for latest
/// and live, official only for stable.
fn in_channel(build: &Build, version: Option<&str>) -> bool {
    version != Some("stable") || build.channel == "official"
}

fn keeping_in(
    catalog: &Catalog,
    platform: &str,
    version: Option<&str>,
    below: &[u64],
    not_before: Option<&str>,
) -> Result<Option<Build>> {
    let floor = version_key(&catalog.floor.version)?;
    let start = match not_before {
        Some(start) => Some(version_key(start)?),
        None => None,
    };
    let mut fits = Vec::new();
    for build in catalog
        .builds
        .iter()
        .filter(|b| b.platform == platform && in_channel(b, version))
    {
        let key = version_key(&build.version)?;
        if key < floor || start.as_ref().is_some_and(|start| key < *start) {
            continue;
        }
        let Some(network) = &build.network else {
            continue;
        };
        if network_key(network)?.as_slice() < below {
            fits.push(build);
        }
    }
    Ok(newest(fits.into_iter())?.cloned())
}

/// The newest build this platform's catalog lists in the channel UOS_VERSION
/// names, at or above the floor and not older than `not_before`, whose UniFi
/// Network is below `below`.
pub fn newest_keeping(
    version: Option<&str>,
    below: &[u64],
    not_before: Option<&str>,
) -> Result<Option<Build>> {
    keeping_in(&catalog()?, platform()?, version, below, not_before)
}

/// The build the catalog lists for `version` on this platform.
pub fn listed(version: &str) -> Result<Option<Build>> {
    let platform = platform()?;
    Ok(catalog()?
        .builds
        .into_iter()
        .find(|b| b.platform == platform && b.version == version))
}

/// The UniFi Network the catalog records for `version` on this platform.
pub fn network_of(version: &str) -> Result<Option<String>> {
    Ok(listed(version)?.and_then(|b| b.network))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_catalog_entry_is_well_formed() {
        let catalog: Catalog = serde_json::from_str(CATALOG).unwrap();
        for b in &catalog.builds {
            assert!(
                ["official", "release-candidate"].contains(&b.channel.as_str()),
                "{}",
                b.channel
            );
            version_key(&b.version).unwrap();
            let hash = b.sha256.as_deref().unwrap();
            assert!(is_sha256(hash), "{} {}", b.version, b.platform);
            assert!(b.size.is_some(), "{} {}", b.version, b.platform);
            check_address(&b.url).unwrap();
        }
    }

    #[test]
    fn latest_takes_any_stage_and_stable_takes_official_only() {
        let catalog: Catalog = serde_json::from_str(
            r#"{"floor": {"version": "5.0.8", "reason": "test"}, "builds": [
                {"version": "6.0.30", "channel": "release-candidate", "platform": "linux-x64", "url": "u"},
                {"version": "6.0.24", "channel": "official", "platform": "linux-x64", "url": "u"},
                {"version": "6.0.40", "channel": "official", "platform": "linux-arm64", "url": "u"},
                {"version": "5.1.42", "channel": "official", "platform": "linux-x64", "url": "u"}
            ]}"#,
        )
        .unwrap();
        let pick = |version, exact| {
            choose_in(&catalog, "linux-x64", version, exact)
                .unwrap()
                .version
        };
        assert_eq!(pick(None, None), "6.0.30");
        assert_eq!(pick(Some("latest"), None), "6.0.30");
        assert_eq!(pick(Some("live"), None), "6.0.30");
        assert_eq!(pick(Some("stable"), None), "6.0.24");
        assert_eq!(pick(Some("5.1.42"), Some("5.1.42")), "5.1.42");
        assert!(choose(Some("4.0.0"), None, None, None).is_err());
        assert!(version_key("5.1.9").unwrap() < version_key("5.1.42").unwrap());
    }

    #[test]
    fn every_6x_build_names_the_network_it_bundles() {
        let catalog: Catalog = serde_json::from_str(CATALOG).unwrap();
        for b in &catalog.builds {
            if version_key(&b.version).unwrap()[0] >= 6 {
                let network = b.network.as_deref().unwrap();
                network_key(network).unwrap();
            }
        }
    }

    #[test]
    fn finds_the_newest_build_whose_network_keeps_the_devices() {
        let catalog: Catalog = serde_json::from_str(
            r#"{"floor": {"version": "5.0.8", "reason": "test"}, "builds": [
                {"version": "6.1.0", "channel": "official", "platform": "linux-x64", "url": "u", "network": "11.0.5-1-1"},
                {"version": "6.0.30", "channel": "release-candidate", "platform": "linux-x64", "url": "u", "network": "10.6.120-1-1"},
                {"version": "6.0.24", "channel": "official", "platform": "linux-x64", "url": "u", "network": "10.6.109-36013-1"},
                {"version": "6.0.40", "channel": "official", "platform": "linux-arm64", "url": "u", "network": "10.6.130-1-1"},
                {"version": "5.1.42", "channel": "official", "platform": "linux-x64", "url": "u"}
            ]}"#,
        )
        .unwrap();
        let below = [11, 0, 0];
        let pick = |version, not_before| {
            keeping_in(&catalog, "linux-x64", version, &below, not_before)
                .unwrap()
                .map(|b| b.version)
        };
        assert_eq!(pick(None, None).as_deref(), Some("6.0.30"));
        assert_eq!(pick(Some("latest"), None).as_deref(), Some("6.0.30"));
        assert_eq!(pick(Some("stable"), None).as_deref(), Some("6.0.24"));
        assert_eq!(pick(Some("stable"), Some("6.0.25")), None);
        assert_eq!(pick(None, Some("6.0.30")).as_deref(), Some("6.0.30"));
        assert_eq!(network_key("10.6.109-36013-1").unwrap(), [10, 6, 109]);
        assert_eq!(network_key("11.0.0").unwrap(), [11, 0, 0]);
    }

    #[test]
    fn refuses_builds_below_the_floor() {
        assert!(below_floor("5.0.6").unwrap().is_some());
        assert!(below_floor("5.1.42").unwrap().is_some());
        assert!(below_floor("6.0.24").unwrap().is_some());
        assert!(below_floor("6.0.27").unwrap().is_none());
        assert!(choose(Some("6.0.24"), None, None, None).is_err());
    }

    #[test]
    fn refuses_an_address_off_ubiquitis_servers() {
        assert!(choose(None, Some("https://example.com/x"), None, None).is_err());
        assert!(choose(None, Some("http://fw-download.ubnt.com/x"), None, None).is_err());
        assert!(
            choose(
                None,
                Some("https://user@fw-download.ubnt.com/x"),
                None,
                None
            )
            .is_err()
        );
        assert!(
            choose(
                None,
                Some("https://fw-download.ubnt.com:8443/x"),
                None,
                None
            )
            .is_err()
        );
    }

    #[test]
    fn takes_an_address_with_or_without_a_hash() {
        let without = choose(None, Some("https://fw-download.ubnt.com/x"), None, None).unwrap();
        assert_eq!(without.sha256, None);
        let hash = "A".repeat(64);
        let with = choose(
            None,
            Some("https://fw-download.ubnt.com/x"),
            Some(&hash),
            None,
        )
        .unwrap();
        assert_eq!(with.sha256, Some("a".repeat(64)));
        assert!(
            choose(
                None,
                Some("https://fw-download.ubnt.com/x"),
                Some("abc"),
                None
            )
            .is_err()
        );
    }

    #[test]
    fn reads_an_installers_version_only_from_an_exact_uos_version() {
        let url = "https://fw-download.ubnt.com/x";
        for channel in [None, Some("latest"), Some("stable")] {
            assert_eq!(
                choose(channel, Some(url), None, None).unwrap().version,
                "given by address"
            );
        }
        assert_eq!(
            choose(Some("6.0.21"), Some(url), None, None)
                .unwrap()
                .version,
            "6.0.21"
        );
        assert!(choose(Some("newest"), Some(url), None, None).is_err());
        assert!(choose(Some("newest"), None, None, None).is_err());
    }
}
