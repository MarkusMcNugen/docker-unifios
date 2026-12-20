//! UOS_VERSION=live: the newest UniFi OS Server release of any stage on
//! Ubiquiti's community release posts, looked up when a container starts.
//! The posts are read through the GraphQL API behind community.ui.com, with
//! the query and fragment text taken from the site's current script bundle,
//! the way scripts/uos-releases.py reads them for the catalog.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use ureq::Agent;

use crate::catalog;
use crate::error::{Context, Error, Result};
use crate::fetch;

const SITE: &str = "https://community.ui.com/releases";
const ORIGIN: &str = "https://community.ui.com";
const API: &str = "https://community.svc.ui.com/";
const DOWNLOADS: &str = "https://fw-download.ubnt.com/data/unifi-os-server/";
const TITLE: &str = "UniFi OS Server";
const BUNDLE: &str = "/assets/index-";
/// The most a page, the script bundle or an answer is read to; a longer one
/// is an error, not cut short.
const MOST: u64 = 64 << 20;

/// A release Ubiquiti's posts name.
#[derive(Debug, PartialEq)]
pub struct Release {
    pub version: String,
    /// The address of its installer for the platform asked for.
    pub url: String,
}

/// The post titled UniFi OS Server with the highest version, and its
/// installer for `platform`.
pub fn newest(platform: &str) -> Result<Release> {
    let agent = fetch::agent();
    let page = get(&agent, SITE)?;
    let bundle = get(&agent, &format!("{ORIGIN}{}", script_bundle(&page)?))?;
    let api = Api::new(&bundle);
    let mut best: Option<(Vec<u64>, String, String)> = None;
    let mut offset: u64 = 0;
    loop {
        let data = api.call(
            &agent,
            "GetReleases",
            json!({"limit": 50, "offset": offset, "searchTerm": TITLE, "sortBy": "LATEST"}),
        )?;
        let releases = &data["releases"];
        let items = releases["items"]
            .as_array()
            .ok_or_else(|| Error::new(format!("GetReleases answered without items: {data}")))?;
        let total = releases["totalCount"].as_u64().ok_or_else(|| {
            Error::new(format!("GetReleases answered without totalCount: {data}"))
        })?;
        for item in items {
            if item["title"].as_str() != Some(TITLE) {
                continue;
            }
            let (Some(version), Some(id)) = (item["version"].as_str(), item["id"].as_str()) else {
                return Err(Error::new(format!(
                    "a {TITLE} post has no version or id: {item}"
                )));
            };
            let key = catalog::version_key(version)?;
            if best.as_ref().is_none_or(|(top, _, _)| key > *top) {
                best = Some((key, version.to_string(), id.to_string()));
            }
        }
        offset += u64::try_from(items.len()).context(|| "count the posts".to_string())?;
        if items.is_empty() || offset >= total {
            break;
        }
    }
    let (_, version, id) =
        best.ok_or_else(|| Error::new(format!("Ubiquiti's release posts list no {TITLE}")))?;
    let release = api.call(&agent, "GetRelease", json!({"id": id}))?;
    let url = installer(&release.to_string(), platform)
        .context(|| format!("the {TITLE} {version} post"))?;
    Ok(Release { version, url })
}

/// The text at `url`.
fn get(agent: &Agent, url: &str) -> Result<String> {
    let mut response = agent.get(url).call().context(|| format!("GET {url}"))?;
    response
        .body_mut()
        .with_config()
        .limit(MOST)
        .read_to_string()
        .context(|| format!("read {url}"))
}

/// The address of the script bundle the releases page loads.
fn script_bundle(page: &str) -> Result<&str> {
    let missing = || Error::new(format!("{SITE} names no script bundle"));
    let start = page.find(&format!("src=\"{BUNDLE}")).ok_or_else(missing)? + "src=\"".len();
    let rest = &page[start..];
    let path = &rest[..rest.find('"').ok_or_else(missing)?];
    match path
        .strip_prefix(BUNDLE)
        .and_then(|name| name.strip_suffix(".js"))
    {
        Some(name) if !name.is_empty() && name.bytes().all(|b| is_word(b) || b == b'-') => Ok(path),
        _ => Err(Error::new(format!(
            "{SITE} names the script bundle {path:?}"
        ))),
    }
}

/// Whether `b` may be part of a GraphQL name.
fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// `text` from its start up to the next backtick, where the bundle's
/// template literal ends, without the literal's `${...}` placeholders.
fn literal(text: &str) -> String {
    let text = text.find('`').map_or(text, |end| &text[..end]);
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("${") {
        out.push_str(&rest[..at]);
        let after = &rest[at + 2..];
        match after.find('}') {
            Some(end) if after[..end].bytes().all(is_word) => rest = &after[end + 1..],
            _ => {
                out.push_str("${");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The names of the fragments `text` spreads with `...Name`.
fn spreads(text: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("...") {
        let after = &rest[at + 3..];
        let end = after.bytes().take_while(|b| is_word(*b)).count();
        if end > 0 {
            names.push(&after[..end]);
        }
        rest = &after[end..];
    }
    names
}

/// The GraphQL operations in the site's script bundle.
struct Api {
    js: String,
    fragments: BTreeMap<String, String>,
}

impl Api {
    fn new(js: &str) -> Self {
        let mut fragments = BTreeMap::new();
        let mut rest = js;
        while let Some(at) = rest.find("fragment ") {
            let text = &rest[at..];
            let mut words = text["fragment ".len()..].split_whitespace();
            if let (Some(name), Some("on"), Some(_)) = (words.next(), words.next(), words.next())
                && name.bytes().all(is_word)
            {
                fragments
                    .entry(name.to_string())
                    .or_insert_with(|| literal(text));
            }
            rest = &text["fragment ".len()..];
        }
        Self {
            js: js.to_string(),
            fragments,
        }
    }

    /// The query `name` with every fragment it spreads, directly or through
    /// another fragment.
    fn document(&self, name: &str) -> Result<String> {
        let head = format!("query {name}");
        let mut search = self.js.as_str();
        let query = loop {
            let at = search.find(&head).ok_or_else(|| {
                Error::new(format!("the site's script bundle has no query {name}"))
            })?;
            let text = &search[at..];
            if text.as_bytes().get(head.len()).is_none_or(|b| !is_word(*b)) {
                break literal(text);
            }
            search = &text[head.len()..];
        };
        let mut needed = BTreeMap::new();
        let mut pending = vec![query.clone()];
        while let Some(text) = pending.pop() {
            for spread in spreads(&text) {
                if let Some(fragment) = self.fragments.get(spread)
                    && !needed.contains_key(spread)
                {
                    needed.insert(spread.to_string(), fragment.clone());
                    pending.push(fragment.clone());
                }
            }
        }
        let mut document = query;
        for fragment in needed.values() {
            document.push('\n');
            document.push_str(fragment);
        }
        Ok(document)
    }

    /// The data the API answers to the query `name` with `variables`.
    fn call(&self, agent: &Agent, name: &str, variables: Value) -> Result<Value> {
        let body =
            json!({"operationName": name, "query": self.document(name)?, "variables": variables})
                .to_string();
        let mut response = agent
            .post(API)
            .header("Content-Type", "application/json")
            .send(body.as_str())
            .context(|| format!("POST {API} {name}"))?;
        let text = response
            .body_mut()
            .with_config()
            .limit(MOST)
            .read_to_string()
            .context(|| format!("read the answer to {name}"))?;
        let mut answer: Value =
            serde_json::from_str(&text).context(|| format!("the answer to {name}"))?;
        match answer.get("errors") {
            None | Some(Value::Null) => {}
            Some(Value::Array(errors)) if errors.is_empty() => {}
            Some(errors) => return Err(Error::new(format!("{name}: {errors}"))),
        }
        match answer.get_mut("data") {
            Some(data) if !data.is_null() => Ok(data.take()),
            _ => Err(Error::new(format!("the answer to {name} holds no data"))),
        }
    }
}

/// The one installer for `platform` that `text` names on Ubiquiti's
/// download server, leaving out checksums and other systems' installers.
fn installer(text: &str, platform: &str) -> Result<String> {
    let marker = format!("-{platform}-");
    let mut found = BTreeSet::new();
    let mut rest = text;
    while let Some(at) = rest.find(DOWNLOADS) {
        let tail = &rest[at..];
        let name = &tail[DOWNLOADS.len()..];
        let end = DOWNLOADS.len()
            + name
                .bytes()
                .take_while(|b| is_word(*b) || *b == b'.' || *b == b'-')
                .count();
        let url = &tail[..end];
        if url.contains(&marker)
            && ![".sha256sum", ".md5sum", ".exe", ".dmg"]
                .iter()
                .any(|s| url.ends_with(s))
        {
            found.insert(url.to_string());
        }
        rest = &tail[end..];
    }
    match found.len() {
        1 => found
            .pop_first()
            .ok_or_else(|| Error::new("the installer set emptied while read")),
        n => Err(Error::new(format!(
            "{n} {platform} installers are named, not one"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_script_bundle_the_releases_page_loads() {
        let page = r#"<html><script type="module" src="/assets/index-Ab_9-x.js"></script>"#;
        assert_eq!(script_bundle(page).unwrap(), "/assets/index-Ab_9-x.js");
        assert!(script_bundle("<html></html>").is_err());
        assert!(script_bundle(r#"src="/assets/index-a/../b.js""#).is_err());
    }

    #[test]
    fn builds_a_query_with_the_fragments_it_spreads() {
        let js = "const a=gql`fragment Basic on Release { id ...Stage }`,b=gql`fragment Stage on Release { stage ${x} }`,\
                  q=gql`query GetReleasesCount { n }`,r=gql`query GetReleases($limit: Int) { releases { items { ...Basic } } }`";
        let api = Api::new(js);
        let document = api.document("GetReleases").unwrap();
        assert!(document.starts_with("query GetReleases($limit: Int) { releases"));
        assert!(document.contains("fragment Basic on Release { id ...Stage }"));
        assert!(document.contains("fragment Stage on Release { stage  }"));
        assert!(!document.contains("GetReleasesCount"));
        assert!(!document.contains('`'));
        assert!(api.document("GetRelease").is_err());
    }

    #[test]
    fn picks_the_one_installer_for_the_platform() {
        let text = r#"{"links":["https://fw-download.ubnt.com/data/unifi-os-server/1a2b-linux-x64-6.0.25-abc.25-x64",
            "https://fw-download.ubnt.com/data/unifi-os-server/1a2b-linux-x64-6.0.25-abc.25-x64.sha256sum",
            "https://fw-download.ubnt.com/data/unifi-os-server/1a2b-linux-x64-6.0.25-abc.25-x64.md5sum",
            "https://fw-download.ubnt.com/data/unifi-os-server/3c4d-linux-arm64-6.0.25-def.25-arm64",
            "https://fw-download.ubnt.com/data/unifi-os-server/5e6f-windows-x64-6.0.25.exe"]}"#;
        assert_eq!(
            installer(text, "linux-x64").unwrap(),
            "https://fw-download.ubnt.com/data/unifi-os-server/1a2b-linux-x64-6.0.25-abc.25-x64"
        );
        assert_eq!(
            installer(text, "linux-arm64").unwrap(),
            "https://fw-download.ubnt.com/data/unifi-os-server/3c4d-linux-arm64-6.0.25-def.25-arm64"
        );
        assert!(installer("{}", "linux-x64").is_err());
        let twice = format!(
            "{text} https://fw-download.ubnt.com/data/unifi-os-server/9z-linux-x64-6.0.26-x.26-x64"
        );
        assert!(installer(&twice, "linux-x64").is_err());
    }
}
