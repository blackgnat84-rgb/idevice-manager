//! Read IPSW files and SHSH blobs without extracting them.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

const MAX_PLIST: u64 = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ipsw {
    pub version: String,
    pub build: String,
    pub products: Vec<String>,
    /// "Erase" and "Update"; empty if the manifest does not say.
    pub behaviors: Vec<String>,
}

/// Read BuildManifest.plist, or Restore.plist in older and custom files.
pub fn read_ipsw(path: &Path) -> Result<Ipsw, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let file = File::open(path).map_err(|error| format!("Cannot open {name}: {error}"))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|_| format!("{name} is damaged, incomplete or not an IPSW"))?;
    let mut bytes = Vec::new();
    let entry = ["BuildManifest.plist", "Restore.plist"]
        .into_iter()
        .find(|entry| archive.index_for_name(entry).is_some())
        .ok_or_else(|| format!("{name} is not iOS firmware"))?;
    archive
        .by_name(entry)
        .map_err(|error| format!("Cannot read {name}: {error}"))?
        .take(MAX_PLIST)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("Cannot read {name}: {error}"))?;
    let unreadable = || format!("{name} has an unreadable manifest");
    let manifest: plist::Dictionary = plist::from_bytes(&bytes).map_err(|_| unreadable())?;
    let text = |key: &str| {
        manifest
            .get(key)
            .and_then(|v| v.as_string())
            .map(str::to_string)
    };
    let products = match manifest
        .get("SupportedProductTypes")
        .and_then(|v| v.as_array())
    {
        Some(list) => list
            .iter()
            .filter_map(|v| v.as_string().map(str::to_string))
            .collect(),
        None => text("ProductType").into_iter().collect(),
    };
    let mut behaviors: Vec<String> = Vec::new();
    for identity in manifest
        .get("BuildIdentities")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
    {
        let behavior = identity.as_dictionary().and_then(|d| {
            d.get("Info")?
                .as_dictionary()?
                .get("RestoreBehavior")?
                .as_string()
        });
        if let Some(behavior) = behavior
            && !behaviors.iter().any(|b| b == behavior)
        {
            behaviors.push(behavior.to_string());
        }
    }
    Ok(Ipsw {
        version: text("ProductVersion").ok_or_else(unreadable)?,
        build: text("ProductBuildVersion").ok_or_else(unreadable)?,
        products,
        behaviors,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blob {
    /// From the AP ticket. Tickets of 32-bit devices do not say.
    pub ecid: Option<u64>,
    /// The nonce generator the blob was saved with, such as 0x1111111111111111.
    pub generator: Option<String>,
}

/// shortcut: gzip-compressed .shsh files of the 32-bit era are refused; add flate2 if
/// someone needs them.
pub fn read_blob(path: &Path) -> Result<Blob, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(MAX_PLIST).read_to_end(&mut bytes))
        .map_err(|error| format!("Cannot read {name}: {error}"))?;
    let blob: plist::Dictionary =
        plist::from_bytes(&bytes).map_err(|_| format!("{name} is not an SHSH blob"))?;
    let ticket = ["ApImg4Ticket", "APTicket"]
        .iter()
        .find_map(|key| blob.get(key)?.as_data())
        .filter(|ticket| !ticket.is_empty())
        .ok_or_else(|| format!("{name} does not contain an AP ticket"))?;
    Ok(Blob {
        ecid: ticket_ecid(ticket),
        generator: blob
            .get("generator")
            .and_then(|v| v.as_string())
            .map(str::to_string),
    })
}

/// The ECID an IM4M ticket was issued for.
fn ticket_ecid(ticket: &[u8]) -> Option<u64> {
    const MARKER: &[u8] = b"\x16\x04ECID\x02"; // IA5String "ECID", then an INTEGER
    let start = ticket.windows(MARKER.len()).position(|w| w == MARKER)? + MARKER.len();
    let length = *ticket.get(start)? as usize;
    let value = ticket.get(start + 1..start + 1 + length)?;
    (1..=9)
        .contains(&length)
        .then(|| value.iter().fold(0u64, |acc, &b| (acc << 8) | u64::from(b)))
}

/// The most recently changed finished download in `directory`.
pub fn newest_ipsw(directory: &Path) -> Option<PathBuf> {
    std::fs::read_dir(directory)
        .ok()?
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|e| e == "ipsw"))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .max()
        .map(|(_, path)| path)
}

#[cfg(test)]
pub mod tests {
    use std::io::Write;

    use super::*;

    pub fn write_ipsw(path: &Path, product: &str, version: &str, behaviors: &[&str]) {
        let identities: String = behaviors
            .iter()
            .map(|b| format!("<dict><key>Info</key><dict><key>RestoreBehavior</key><string>{b}</string></dict></dict>"))
            .collect();
        let manifest = format!(
            "<plist version=\"1.0\"><dict>\
             <key>ProductVersion</key><string>{version}</string>\
             <key>ProductBuildVersion</key><string>TEST1</string>\
             <key>SupportedProductTypes</key><array><string>{product}</string></array>\
             <key>BuildIdentities</key><array>{identities}</array></dict></plist>"
        );
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        zip.start_file(
            "BuildManifest.plist",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(manifest.as_bytes()).unwrap();
        zip.finish().unwrap();
    }

    pub fn write_blob(path: &Path, ecid: u64, generator: &str) {
        let mut ticket = b"0\x82IM4M\x16\x04ECID\x02\x06".to_vec();
        ticket.extend_from_slice(&ecid.to_be_bytes()[2..]);
        let value = plist::Value::Dictionary(plist::Dictionary::from_iter([
            ("ApImg4Ticket".to_string(), plist::Value::Data(ticket)),
            ("generator".to_string(), generator.into()),
        ]));
        value.to_file_xml(path).unwrap();
    }

    #[test]
    fn reads_the_manifest_and_the_blob() {
        let dir = tempfile::tempdir().unwrap();
        let ipsw = dir.path().join("a.ipsw");
        write_ipsw(&ipsw, "iPad2,7", "9.3.5", &["Erase", "Update", "Erase"]);
        let info = read_ipsw(&ipsw).unwrap();
        assert_eq!(
            (info.version.as_str(), info.build.as_str()),
            ("9.3.5", "TEST1")
        );
        assert_eq!(
            (info.products, info.behaviors),
            (
                vec!["iPad2,7".to_string()],
                vec!["Erase".to_string(), "Update".into()]
            )
        );

        std::fs::write(dir.path().join("b.ipsw"), "not a zip").unwrap();
        assert!(
            read_ipsw(&dir.path().join("b.ipsw"))
                .unwrap_err()
                .contains("damaged")
        );

        let blob = dir.path().join("x.shsh2");
        write_blob(&blob, 0x1A2B3C4D5E6F, "0x1111111111111111");
        let blob = read_blob(&blob).unwrap();
        assert_eq!(blob.ecid, Some(0x1A2B3C4D5E6F));
        assert_eq!(blob.generator.as_deref(), Some("0x1111111111111111"));
        assert!(read_blob(&ipsw).is_err());
    }

    #[test]
    fn finds_the_newest_ipsw() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(newest_ipsw(dir.path()), None);
        for name in ["old.ipsw", "new.ipsw", "newer.ipsw.part"] {
            std::fs::write(dir.path().join(name), "").unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(newest_ipsw(dir.path()), Some(dir.path().join("new.ipsw")));
    }
}
