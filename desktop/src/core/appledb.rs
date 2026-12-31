//! Device, firmware and jailbreak data from AppleDB (api.appledb.dev), cached for a day.
//!
//! The shapes follow AppleDB's deploy.js: `/ios/iOS/main.json.gz` holds iOS and iPadOS
//! builds with their OTAs (the uncompressed main.json has no OTAs), `signed` lists the
//! devices still signed, and `/compat/<device>/<build>.json` holds whole jailbreak
//! entries.

use std::fmt;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use serde::de::{DeserializeSeed, SeqAccess, Visitor};

const BASE: &str = "https://api.appledb.dev";
const TTL: Duration = Duration::from_secs(24 * 3600);

#[derive(Clone)]
pub struct AppleDb {
    http: reqwest::Client,
    /// Parsed firmware lists by model; reading the whole list takes seconds.
    builds: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, Vec<Build>>>>,
    base: String,
    cache: PathBuf,
}

impl AppleDb {
    pub fn new() -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let cache = std::env::var_os("XDG_CACHE_HOME")
            .map_or_else(|| home.join(".cache"), PathBuf::from)
            .join("idevice-manager")
            .join("appledb");
        Self::with(BASE.into(), cache)
    }

    fn with(base: String, cache: PathBuf) -> Self {
        let http = reqwest::Client::builder()
            .user_agent("idevice-manager")
            .connect_timeout(Duration::from_secs(15))
            .build()
            .expect("the HTTP client builds");
        Self {
            http,
            builds: Default::default(),
            base,
            cache,
        }
    }

    /// The file at `path`, from the cache while it is younger than a day. If AppleDB
    /// cannot be reached, an older copy is better than nothing. `Ok(None)` means AppleDB
    /// has no such file.
    async fn get(&self, path: &str) -> Result<Option<PathBuf>, String> {
        let file = self
            .cache
            .join(path.trim_start_matches('/').replace('/', "_"));
        let age = std::fs::metadata(&file)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|time| time.elapsed().ok());
        if age.is_some_and(|age| age < TTL) {
            return Ok(Some(file));
        }
        match self.download(path, &file).await {
            Ok(found) => Ok(found.then_some(file)),
            Err(_) if age.is_some() => Ok(Some(file)),
            Err(error) => Err(error),
        }
    }

    async fn download(&self, path: &str, file: &Path) -> Result<bool, String> {
        let url = format!("{}{path}", self.base);
        let failed = |error: reqwest::Error| format!("Could not reach AppleDB: {error}");
        let response = self.http.get(&url).send().await.map_err(failed)?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(false);
        }
        let response = response.error_for_status().map_err(failed)?;
        let bytes = response.bytes().await.map_err(failed)?;
        let partial = file.with_extension("download");
        let write = async {
            tokio::fs::create_dir_all(&self.cache).await?;
            tokio::fs::write(&partial, &bytes).await?;
            tokio::fs::rename(&partial, file).await
        };
        write
            .await
            .map_err(|e| format!("Could not save the AppleDB cache: {e}"))?;
        Ok(true)
    }

    async fn json<T: for<'de> Deserialize<'de>>(&self, path: &str) -> Result<Option<T>, String> {
        let Some(file) = self.get(path).await? else {
            return Ok(None);
        };
        let bytes = tokio::fs::read(&file).await.map_err(|e| e.to_string())?;
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| format!("AppleDB sent something unexpected for {path}: {e}"))
    }

    pub async fn device(&self, product: &str) -> Result<Option<DeviceMeta>, String> {
        self.json(&format!("/device/{product}.json")).await
    }

    /// Builds for this model, newest first.
    pub async fn firmwares(&self, product: &str) -> Result<Vec<Build>, String> {
        if let Some(builds) = self.builds.lock().unwrap().get(product) {
            return Ok(builds.clone());
        }
        let file = self
            .get("/ios/iOS/main.json.gz")
            .await?
            .ok_or("AppleDB has no firmware list")?;
        let product = product.to_string();
        // About 280 MB once decompressed, so it is filtered while it is read.
        let memo = self.builds.clone();
        tokio::task::spawn_blocking(move || {
            let builds = builds_in(&file, &product)?;
            memo.lock().unwrap().insert(product, builds.clone());
            Ok(builds)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    pub async fn jailbreaks(&self, product: &str, build: &str) -> Result<Vec<Jailbreak>, String> {
        let found: Option<Vec<RawJailbreak>> = self
            .json(&format!("/compat/{product}/{build}.json"))
            .await?;
        Ok(found
            .unwrap_or_default()
            .into_iter()
            .map(|jb| Jailbreak {
                name: jb.name,
                url: jb.info.website.map(|w| w.url),
            })
            .collect())
    }
}

/// A string, or a list of them; AppleDB uses both.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum OneOrMany {
    #[default]
    None,
    One(String),
    Many(Vec<String>),
}

impl OneOrMany {
    pub fn first(&self) -> Option<&str> {
        match self {
            OneOrMany::None => None,
            OneOrMany::One(one) => Some(one),
            OneOrMany::Many(many) => many.first().map(String::as_str),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct DeviceMeta {
    pub name: String,
    #[serde(default)]
    pub soc: OneOrMany,
    #[serde(default)]
    pub arch: Option<String>,
    #[serde(default)]
    pub board: OneOrMany,
    #[serde(default)]
    pub model: OneOrMany,
}

/// `true` for every device, or the devices still signed. Missing means unsigned.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum SignedStatus {
    All(bool),
    Devices(Vec<String>),
}

impl SignedStatus {
    fn includes(&self, product: &str) -> bool {
        match self {
            SignedStatus::All(all) => *all,
            SignedStatus::Devices(devices) => devices.iter().any(|d| d == product),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Ipsw,
    Ota,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Build {
    pub version: String,
    pub build: String,
    pub beta: bool,
    pub released: String,
    pub signed: bool,
    pub files: Vec<FirmwareFile>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirmwareFile {
    pub kind: Kind,
    pub url: String,
    pub sha256: Option<String>,
    pub sha1: Option<String>,
    pub size: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Jailbreak {
    pub name: String,
    pub url: Option<String>,
}

#[derive(Deserialize)]
struct RawJailbreak {
    name: String,
    #[serde(default)]
    info: JailbreakInfo,
}

#[derive(Default, Deserialize)]
struct JailbreakInfo {
    website: Option<Website>,
}

#[derive(Deserialize)]
struct Website {
    url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawBuild {
    version: String,
    #[serde(default)]
    build: Option<String>,
    #[serde(default)]
    beta: bool,
    #[serde(default)]
    rc: bool,
    #[serde(default)]
    released: String,
    #[serde(default)]
    signed: Option<SignedStatus>,
    #[serde(default)]
    device_map: Vec<String>,
    #[serde(default)]
    sources: Vec<Source>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Source {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    device_map: Vec<String>,
    #[serde(default)]
    links: Vec<Link>,
    #[serde(default)]
    hashes: Hashes,
    #[serde(default)]
    size: Option<u64>,
    /// Set on delta updates, which are not whole firmware.
    #[serde(default)]
    prerequisite_build: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct Link {
    url: String,
    #[serde(default)]
    preferred: bool,
    #[serde(default = "yes")]
    active: bool,
}

fn yes() -> bool {
    true
}

#[derive(Default, Deserialize)]
struct Hashes {
    #[serde(rename = "sha2-256")]
    sha256: Option<String>,
    sha1: Option<String>,
}

impl RawBuild {
    fn for_device(self, product: &str) -> Option<Build> {
        if !self.device_map.iter().any(|d| d == product) {
            return None;
        }
        let files = self
            .sources
            .into_iter()
            .filter(|s| s.device_map.iter().any(|d| d == product))
            .filter(|s| s.prerequisite_build.is_none())
            .filter_map(|s| {
                let kind = match s.kind.as_str() {
                    "ipsw" => Kind::Ipsw,
                    "ota" => Kind::Ota,
                    _ => return None,
                };
                let active = s.links.iter().filter(|l| l.active);
                let link = active
                    .clone()
                    .find(|l| l.preferred)
                    .or(active.clone().next())?;
                Some(FirmwareFile {
                    kind,
                    url: link.url.clone(),
                    sha256: s.hashes.sha256.map(|h| h.to_lowercase()),
                    sha1: s.hashes.sha1.map(|h| h.to_lowercase()),
                    size: s.size,
                })
            })
            .collect();
        Some(Build {
            signed: self.signed.is_some_and(|s| s.includes(product)),
            version: self.version,
            build: self.build.unwrap_or_default(),
            beta: self.beta || self.rc,
            released: self.released,
            files,
        })
    }
}

fn builds_in(file: &Path, product: &str) -> Result<Vec<Build>, String> {
    let reader = std::fs::File::open(file).map_err(|e| e.to_string())?;
    let reader = BufReader::new(flate2::read::GzDecoder::new(BufReader::new(reader)));
    let mut deserializer = serde_json::Deserializer::from_reader(reader);
    let mut builds = Filter(product)
        .deserialize(&mut deserializer)
        .map_err(|e| format!("The AppleDB firmware list is damaged: {e}"))?;
    builds.sort_by(|a, b| b.released.cmp(&a.released));
    Ok(builds)
}

/// Keeps only the builds for one model while the list is read.
struct Filter<'a>(&'a str);

impl<'de> DeserializeSeed<'de> for Filter<'_> {
    type Value = Vec<Build>;
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<Vec<Build>, D::Error> {
        d.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for Filter<'_> {
    type Value = Vec<Build>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a list of builds")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<Build>, A::Error> {
        let mut builds = Vec::new();
        while let Some(raw) = seq.next_element::<RawBuild>()? {
            builds.extend(raw.for_device(self.0));
        }
        Ok(builds)
    }
}

#[cfg(test)]
pub mod tests {
    use std::io::Write;

    use super::*;

    /// Shaped like AppleDB's output, trimmed.
    pub const CATALOG: &str = r#"[
      {"osStr":"iOS","version":"9.3.5","build":"13G36","released":"2016-08-25","beta":false,
       "signed":[],"deviceMap":["iPad2,7","iPad7,3"],"sources":[
        {"type":"ipsw","deviceMap":["iPad2,7"],"size":1500,
         "links":[{"url":"http://appldnld.apple.com/a/iPad2,7_9.3.5_13G36_Restore.ipsw","preferred":false,"active":true},
                  {"url":"https://secure-appldnld.apple.com/a/iPad2,7_9.3.5_13G36_Restore.ipsw","preferred":true,"active":true}],
         "hashes":{"sha1":"ABCDEF"}},
        {"type":"ota","deviceMap":["iPad2,7"],"prerequisiteBuild":["13G34"],
         "links":[{"url":"https://x/delta.zip","active":true}],"hashes":{}}]},
      {"osStr":"iPadOS","version":"9.3.6","build":"13G37","released":"2019-07-22",
       "signed":["iPad2,7"],"deviceMap":["iPad2,7"],"sources":[
        {"type":"ota","deviceMap":["iPad2,7"],"size":900,
         "links":[{"url":"https://updates.cdn-apple.com/b/full.zip","active":true}],
         "hashes":{"sha2-256":"1234"}}]},
      {"osStr":"iOS","version":"10.0 beta 1","build":"14A5261v","released":"2016-06-13",
       "beta":true,"signed":true,"deviceMap":["iPad7,3"],"sources":[]},
      {"osStr":"iOS","version":"1.0","released":"","deviceMap":["iPhone1,1"]}
    ]"#;

    pub fn write_catalog(dir: &Path) {
        let file = std::fs::File::create(dir.join("ios_iOS_main.json.gz")).unwrap();
        let mut gz = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
        gz.write_all(CATALOG.as_bytes()).unwrap();
        gz.finish().unwrap();
    }

    pub fn offline(dir: &Path) -> AppleDb {
        // Nothing listens there, so only the cache answers.
        AppleDb::with("http://127.0.0.1:9".into(), dir.to_owned())
    }

    #[tokio::test]
    async fn builds_are_filtered_by_model_and_signing() {
        let dir = tempfile::tempdir().unwrap();
        write_catalog(dir.path());
        let db = offline(dir.path());
        let builds = db.firmwares("iPad2,7").await.unwrap();
        let names: Vec<_> = builds
            .iter()
            .map(|b| (b.build.as_str(), b.signed))
            .collect();
        assert_eq!(names, [("13G37", true), ("13G36", false)]);
        let ipsw = &builds[1].files;
        assert_eq!(ipsw.len(), 1, "delta OTAs are left out");
        assert!(ipsw[0].url.starts_with("https://secure-appldnld"));
        assert_eq!(ipsw[0].sha1.as_deref(), Some("abcdef"));
        assert_eq!(builds[0].files[0].sha256.as_deref(), Some("1234"));

        let builds = db.firmwares("iPad7,3").await.unwrap();
        assert!(builds[1].beta && builds[1].signed); // signed: true
        assert!(db.firmwares("iPhone9,9").await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn device_and_jailbreaks_come_from_the_cache_and_absence_is_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("device_iPad7,3.json"),
            r#"{"name":"iPad Pro (10.5-inch) Wi-Fi","identifier":["iPad7,3"],"soc":"A10X",
                "arch":"arm64","board":["J207AP"],"model":["A1701"],"colors":[]}"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("compat_iPad2,7_12H321.json"),
            r#"[{"name":"etasonJB","priority":1,"info":{"website":{"name":"x","url":"https://x"}}},
                {"name":"Home Depot","info":{}}]"#,
        )
        .unwrap();
        let db = offline(dir.path());
        let device = db.device("iPad7,3").await.unwrap().unwrap();
        assert_eq!(
            (device.soc.first(), device.board.first()),
            (Some("A10X"), Some("J207AP"))
        );
        let jbs = db.jailbreaks("iPad2,7", "12H321").await.unwrap();
        assert_eq!(jbs[0].url.as_deref(), Some("https://x"));
        assert_eq!(jbs[1].name, "Home Depot");
        // Not cached and AppleDB unreachable: an error, not an empty list.
        assert!(db.jailbreaks("iPad2,7", "13G36").await.is_err());
    }
}

/// Reads a real AppleDB firmware list: `IDM_APPLEDB_DIR=<dir with ios_iOS_main.json.gz>
/// cargo test real_catalog -- --ignored`.
#[cfg(test)]
#[tokio::test]
#[ignore]
async fn real_catalog() {
    let dir = PathBuf::from(std::env::var_os("IDM_APPLEDB_DIR").unwrap());
    let db = AppleDb::with("http://127.0.0.1:9".into(), dir);
    let begin = std::time::Instant::now();
    let builds = db.firmwares("iPad2,7").await.unwrap();
    println!("{} builds in {:?}", builds.len(), begin.elapsed());
    for build in builds.iter().filter(|b| b.signed || b.build == "12H321") {
        println!(
            "{} {} signed={} {:?}",
            build.version, build.build, build.signed, build.files
        );
    }
    assert!(builds.iter().any(|b| b.build == "12H321"));
}
