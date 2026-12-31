//! Which restore methods fit a device and a target version.
//!
//! The rules come from the tools' own documentation: futurerestore's README, the
//! ios.cfw.guide turdus merula guides, surrealra1n's "Supported Devices" wiki page and
//! Legacy iOS Kit's README and wiki. Check there before changing them.

use super::version;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Generation {
    /// S5L8900 to A4.
    Legacy,
    A5,
    A6,
    A7,
    A8,
    A9,
    A10,
    A11,
    A12,
    A13,
    A14OrNewer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chip {
    pub generation: Generation,
    pub name: &'static str,
}

impl Chip {
    pub fn from_cpid(cpid: u32) -> Option<Self> {
        use Generation::*;
        let (generation, name) = match cpid {
            0x8900 => (Legacy, "S5L8900"),
            0x8720 => (Legacy, "S5L8720"),
            0x8920 => (Legacy, "S5L8920"),
            0x8922 => (Legacy, "S5L8922"),
            0x8930 => (Legacy, "A4"),
            0x8940 | 0x8942 | 0x8947 => (A5, "A5"),
            0x8945 => (A5, "A5X"),
            0x8950 => (A6, "A6"),
            0x8955 => (A6, "A6X"),
            0x8960 => (A7, "A7"),
            0x7000 => (A8, "A8"),
            0x7001 => (A8, "A8X"),
            0x8000 | 0x8003 => (A9, "A9"),
            0x8001 => (A9, "A9X"),
            0x8010 => (A10, "A10 Fusion"),
            0x8011 => (A10, "A10X Fusion"),
            0x8015 => (A11, "A11 Bionic"),
            0x8020 => (A12, "A12 Bionic"),
            0x8027 => (A12, "A12X/A12Z Bionic"),
            0x8030 => (A13, "A13 Bionic"),
            0x8101..=0x81ff | 0x6000..=0x6fff => (A14OrNewer, "A14 or newer"),
            _ => return None,
        };
        Some(Self { generation, name })
    }

    /// The checkm8 bootrom exploit covers A5 to A11.
    pub fn checkm8(self) -> bool {
        (Generation::A5..=Generation::A11).contains(&self.generation)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Idevicerestore,
    Futurerestore,
    TurdusMerula,
    /// Interactive menu scripts, explained but not run from here.
    Surrealra1n,
    LegacyIosKit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Method {
    pub backend: Backend,
    pub title: String,
    pub tethered: bool,
    pub needs_blob: bool,
    pub needs_pwned_dfu: bool,
    pub hardware: Option<&'static str>,
    /// What this app runs. Empty for methods it only explains.
    pub tools: &'static [&'static str],
    /// The guide or documentation the method follows.
    pub guide: Option<&'static str>,
    pub notes: Vec<String>,
}

impl Method {
    pub fn runs_here(&self) -> bool {
        !self.tools.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Advice {
    pub chip: Option<Chip>,
    pub methods: Vec<Method>,
    pub recommended: Option<usize>,
}

pub struct RestoreAdvisor;

impl RestoreAdvisor {
    /// Methods for this model, for `target` if it is known. `current` is the installed
    /// version, used to tell a downgrade from an update.
    pub fn analyze(
        product: &str,
        chip: Option<Chip>,
        current: Option<&str>,
        target: Option<&str>,
    ) -> Advice {
        let target = target.map(version);
        // Half-open: "12.x" is ("11.3", "13").
        let fits = |ranges: &[(&str, &str)]| {
            target.as_ref().is_none_or(|t| {
                ranges
                    .iter()
                    .any(|(low, high)| *t >= version(low) && *t < version(high))
            })
        };
        let mut methods = vec![Method {
            backend: Backend::Idevicerestore,
            title: "Signed restore or update".into(),
            tethered: false,
            needs_blob: false,
            needs_pwned_dfu: false,
            hardware: None,
            tools: &["idevicerestore"],
            guide: None,
            notes: vec!["Works only while Apple still signs the version in the IPSW.".into()],
        }];
        let ios_device = ["iPhone", "iPad", "iPod"]
            .iter()
            .any(|prefix| product.starts_with(prefix));
        let Some(chip) = chip.filter(|_| ios_device) else {
            return Advice {
                chip,
                methods,
                recommended: Some(0),
            };
        };
        use Generation::*;
        let generation = chip.generation;

        for (ota, products) in LEGACY_OTA {
            let end = format!("{ota}.0.1");
            if products.contains(&product) && fits(&[(ota, &end)]) {
                let mut notes = vec![
                    format!(
                        "Apple still signs iOS {ota} for this model as an over-the-air update, \
                         so no SHSH blobs are needed."
                    ),
                    "Legacy iOS Kit prepares the firmware and runs this restore; this app does \
                     not. See github.com/LukeZGD/Legacy-iOS-Kit."
                        .into(),
                ];
                notes.push(match generation {
                    A7 => "The device must be in pwned DFU mode (gaster). checkm8 on A7 is less \
                           reliable on Linux than on macOS: retry if it fails."
                        .into(),
                    A5 => "The device must be in pwned DFU mode. gaster does not support A5; \
                           follow Legacy iOS Kit's instructions for A5."
                        .into(),
                    _ => "The device must be in pwned DFU mode.".into(),
                });
                methods.push(Method {
                    backend: Backend::LegacyIosKit,
                    title: format!("Signed OTA restore to iOS {ota}"),
                    tethered: false,
                    needs_blob: false,
                    needs_pwned_dfu: true,
                    hardware: None,
                    tools: &[],
                    guide: Some("https://github.com/LukeZGD/Legacy-iOS-Kit/wiki"),
                    notes,
                });
            }
        }

        // Ahead of futurerestore: it does not depend on the signed SEP.
        if matches!(generation, A9 | A10) && fits(&[("9.0", "999")]) {
            for tethered in [false, true] {
                methods.push(turdus_merula(generation, tethered, &target));
            }
        }

        if (A7..=A13).contains(&generation) && futurerestore_fits(generation, &target) {
            let mut notes = vec![
                "Needs an SHSH blob saved for this device and this version. Before starting, \
                 set the device's generator to the blob's, which needs a jailbreak."
                    .into(),
                "Only versions that work with the currently signed SEP and baseband can be \
                 restored. futurerestore checks this and stops otherwise."
                    .into(),
                "This erases the device.".into(),
            ];
            match generation {
                A8 => notes.push(
                    "With the signed SEP: iOS 11.3 to 12.x on models that stopped at iOS 12, \
                     and 14.0 or later on models that stopped at iPadOS 15."
                        .into(),
                ),
                A9 | A10 => notes.push(
                    "turdus merula can restore versions that the signed SEP does not support."
                        .into(),
                ),
                A11 => notes.push(
                    "iOS 14.3 to 15.x needs extra steps that this app does not do, and breaks \
                     Face ID, Touch ID, the passcode, SMS, iMessage and VPNs. Use Legacy iOS \
                     Kit for those."
                        .into(),
                ),
                A12 | A13 => notes.push(
                    "The blob must have been saved with a matching generator and APNonce pair \
                     (nonce entanglement)."
                        .into(),
                ),
                _ => {}
            }
            methods.push(Method {
                backend: Backend::Futurerestore,
                title: "SHSH blob restore (futurerestore)".into(),
                tethered: false,
                needs_blob: true,
                needs_pwned_dfu: false,
                hardware: None,
                tools: &["futurerestore"],
                guide: Some("https://github.com/futurerestore/futurerestore#readme"),
                notes,
            });
        }

        if let Some(ranges) = surrealra1n_ranges(product)
            && fits(ranges)
        {
            let mut notes = vec![
                "surrealra1n is an interactive menu: run ./surrealra1n.sh in a terminal, from \
                 its own folder and not as root. This app does not start it."
                    .into(),
                "Tethered: the device needs a computer to start after every restart or \
                 power-off."
                    .into(),
            ];
            let mut hardware = None;
            if matches!(generation, A12 | A13) {
                hardware = Some("a board flashed with usbliter8");
                notes.push(
                    "Very experimental. A12 and A13 devices are put into pwned DFU with a \
                     usbliter8 board; see the usbliter8 project for supported boards."
                        .into(),
                );
                notes.push(
                    "Afterwards the passcode, Face ID and Touch ID cannot be set up, and the \
                     haptic Home button does not work."
                        .into(),
                );
            }
            methods.push(Method {
                backend: Backend::Surrealra1n,
                title: "Tethered downgrade (surrealra1n)".into(),
                tethered: true,
                needs_blob: false,
                needs_pwned_dfu: true,
                hardware,
                tools: &[],
                guide: Some("https://github.com/pwnerblu/surrealra1n/wiki"),
                notes,
            });
        }

        if generation <= A6 {
            let blobless = NO_BLOBS_NEEDED.contains(&product);
            methods.push(Method {
                backend: Backend::LegacyIosKit,
                title: "Unsigned restore (powdersn0w or DRA v6)".into(),
                tethered: false,
                needs_blob: !blobless,
                needs_pwned_dfu: true,
                hardware: None,
                tools: &[],
                guide: Some("https://github.com/LukeZGD/Legacy-iOS-Kit/wiki"),
                notes: vec![
                    if blobless {
                        "This model needs no saved blobs: the exploit uses a version Apple \
                         still signs."
                            .into()
                    } else {
                        "powdersn0w needs SHSH blobs for iOS 7 on most models.".into()
                    },
                    "Run it with Legacy iOS Kit, which builds the custom firmware. Restoring \
                     below iOS 9 also needs its Clear NVRAM step afterwards."
                        .into(),
                ],
            });
        }

        let downgrade = match (current, &target) {
            (Some(current), Some(target)) => *target < version(current),
            _ => false,
        };
        let recommended = if downgrade {
            methods
                .iter()
                .position(|m| m.backend != Backend::Idevicerestore && !m.tethered)
        } else {
            Some(0)
        };
        Advice {
            chip: Some(chip),
            methods,
            recommended,
        }
    }
}

fn futurerestore_fits(generation: Generation, target: &Option<Vec<u32>>) -> bool {
    let Some(target) = target else { return true };
    match generation {
        // 14.3 to 15.x needs a patched restore; see the note.
        Generation::A11 => *target >= version("16.6"),
        _ => true,
    }
}

fn turdus_merula(generation: Generation, tethered: bool, target: &Option<Vec<u32>>) -> Method {
    let major = target.as_ref().and_then(|t| t.first().copied());
    let mut notes = vec![
        "Uses turdusra1n and turdus_merula from sep.lol. The Linux version is a public beta; \
         AMD Ryzen computers and virtual machines often fail."
            .into(),
        "Before starting, run 'sudo systemctl stop usbmuxd' and then 'sudo usbmuxd -f -p' in a \
         terminal. The guide runs turdus merula with sudo; this app runs it as you, so your \
         user needs USB access to the device."
            .into(),
        "Each step starts with the device in recovery mode; turdusra1n then tells you how to \
         enter DFU mode."
            .into(),
    ];
    if tethered {
        notes.push(
            "Tethered: the device needs this computer to start (Just Boot) after every restart \
             or power-off."
                .into(),
        );
    } else {
        notes.push("Needs an SHSH blob saved for this device and this version.".into());
        if major.is_some_and(|m| m >= 16) {
            notes.push(
                "For iPadOS 16 or later the blob must also contain cryptex1 information.".into(),
            );
        }
        if major.is_some_and(|m| m < 11) {
            notes.push(
                "For iOS 10.0 to 10.3.2, first do a tethered restore to iOS 10.3.3; for iOS 9, \
                 to iOS 10.2.1."
                    .into(),
            );
        }
    }
    if generation == Generation::A10 && major == Some(10) {
        notes.push(
            "Cellular A10X iPad Pros and some iPhone 7s cannot activate on iOS 10, because the \
             latest baseband is used."
                .into(),
        );
    }
    if generation == Generation::A9 {
        notes.push("A9 restores fail now and then: start again from the first step.".into());
    }
    Method {
        backend: Backend::TurdusMerula,
        title: if tethered {
            "Tethered restore (turdus merula)".into()
        } else {
            "SHSH blob restore (turdus merula)".into()
        },
        tethered,
        needs_blob: !tethered,
        needs_pwned_dfu: true,
        hardware: None,
        tools: &["turdusra1n", "turdus_merula"],
        guide: Some(if tethered {
            "https://ios.cfw.guide/turdusmerula-tethered-linux"
        } else {
            "https://ios.cfw.guide/turdusmerula-linux"
        }),
        notes,
    }
}

/// From surrealra1n's Supported Devices page. 14.0 beta 4 is the real start for A12.
fn surrealra1n_ranges(product: &str) -> Option<&'static [(&'static str, &'static str)]> {
    Some(match product {
        "iPhone6,1" | "iPhone6,2" | "iPad4,1" | "iPad4,2" | "iPad4,3" | "iPad4,4" | "iPad4,5" => {
            &[("10.1", "999")]
        }
        "iPad4,6" => &[("11.3", "999")],
        "iPhone7,1" | "iPhone7,2" => &[("10.3", "10.4"), ("11.3", "999")],
        "iPad5,1" | "iPad5,2" => &[("10.1", "10.3.4"), ("11.3", "999")],
        "iPad5,3" | "iPad5,4" => &[("11.3", "999")],
        p if p.starts_with("iPhone10,") => &[("14.3", "15.6.2")],
        p if p.starts_with("iPhone11,") => &[("14.0", "16.6.2")],
        "iPad11,1" | "iPad11,2" | "iPad11,3" | "iPad11,4" => &[("14.0", "16.6.2")],
        "iPhone12,1" | "iPhone12,3" | "iPhone12,5" => &[("13.4", "16.6.2")],
        "iPhone12,8" => &[("13.4.1", "16.6.2")],
        _ => return None,
    })
}

/// From Legacy iOS Kit's README.
const LEGACY_OTA: &[(&str, &[&str])] = &[
    ("6.1.3", &["iPhone4,1", "iPad2,1", "iPad2,2", "iPad2,3"]),
    (
        "8.4.1",
        &[
            "iPhone4,1",
            "iPhone5,1",
            "iPhone5,2",
            "iPad2,1",
            "iPad2,2",
            "iPad2,3",
            "iPad2,4",
            "iPad2,5",
            "iPad2,6",
            "iPad2,7",
            "iPad3,1",
            "iPad3,2",
            "iPad3,3",
            "iPad3,4",
            "iPad3,5",
            "iPad3,6",
            "iPod5,1",
        ],
    ),
    (
        "10.3.3",
        &[
            "iPhone6,1",
            "iPhone6,2",
            "iPad4,1",
            "iPad4,2",
            "iPad4,3",
            "iPad4,4",
            "iPad4,5",
        ],
    ),
];

/// powdersn0w and DRA v6 models that need no saved blobs (Legacy iOS Kit wiki).
const NO_BLOBS_NEEDED: &[&str] = &[
    "iPad1,1",
    "iPod3,1",
    "iPhone3,1",
    "iPhone3,2",
    "iPhone3,3",
    "iPad2,1",
    "iPad2,2",
    "iPad2,3",
    "iPhone4,1",
    "iPod4,1",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn advise(product: &str, cpid: u32, current: &str, target: Option<&str>) -> Advice {
        RestoreAdvisor::analyze(product, Chip::from_cpid(cpid), Some(current), target)
    }

    fn titles(advice: &Advice) -> Vec<&str> {
        advice.methods.iter().map(|m| m.title.as_str()).collect()
    }

    fn has(advice: &Advice, backend: Backend) -> bool {
        advice.methods.iter().any(|m| m.backend == backend)
    }

    #[test]
    fn chips_come_from_the_cpid() {
        let generation = |cpid| Chip::from_cpid(cpid).unwrap().generation;
        assert_eq!(generation(0x8930), Generation::Legacy);
        assert_eq!(generation(0x8942), Generation::A5);
        assert_eq!(generation(0x8011), Generation::A10);
        assert_eq!(generation(0x8120), Generation::A14OrNewer);
        assert_eq!(generation(0x6000), Generation::A14OrNewer);
        assert!(Chip::from_cpid(0x1234).is_none());
        assert!(Chip::from_cpid(0x8015).unwrap().checkm8());
        assert!(!Chip::from_cpid(0x8020).unwrap().checkm8());
    }

    #[test]
    fn legacy_and_a4() {
        let advice = advise("iPhone3,1", 0x8930, "7.1.2", Some("6.1.3"));
        assert!(has(&advice, Backend::LegacyIosKit));
        let unsigned = advice.methods.last().unwrap();
        assert!(!unsigned.needs_blob); // iPhone 4 needs none
        assert_eq!(advice.recommended, Some(1));
    }

    #[test]
    fn a5_and_a6_ota() {
        // The user's iPad mini on 9.3.5, going to 8.4.1.
        let advice = advise("iPad2,7", 0x8942, "9.3.5", Some("8.4.1"));
        assert_eq!(titles(&advice)[1], "Signed OTA restore to iOS 8.4.1");
        assert_eq!(advice.recommended, Some(1));
        assert!(advice.methods.last().unwrap().needs_blob); // mini 1 needs iOS 7 blobs
        // 6.1.3 is not offered for iPad2,4, nor 8.4.1 for the iPhone 5C.
        let advice = advise("iPad2,4", 0x8942, "9.3.5", Some("6.1.3"));
        assert!(!titles(&advice).iter().any(|t| t.contains("OTA")));
        let advice = advise("iPhone5,3", 0x8950, "10.3.3", None);
        assert!(!titles(&advice).iter().any(|t| t.contains("OTA")));
        let advice = advise("iPhone4,1", 0x8940, "9.3.6", None);
        assert_eq!(
            titles(&advice).iter().filter(|t| t.contains("OTA")).count(),
            2
        );
    }

    #[test]
    fn a7_ota_and_futurerestore() {
        let advice = advise("iPhone6,1", 0x8960, "12.5.7", Some("10.3.3"));
        let ota = &advice.methods[1];
        assert!(ota.title.ends_with("10.3.3") && ota.needs_pwned_dfu);
        assert!(ota.notes.iter().any(|n| n.contains("gaster")));
        assert!(has(&advice, Backend::Futurerestore));
        assert!(has(&advice, Backend::Surrealra1n));
        let advice = advise("iPad4,6", 0x8960, "12.5.7", Some("10.3.3"));
        assert!(!has(&advice, Backend::LegacyIosKit));
        assert!(!has(&advice, Backend::Surrealra1n)); // only 11.3 and later
    }

    #[test]
    fn a8_ranges() {
        let advice = advise("iPhone7,2", 0x7000, "12.5.7", Some("10.3.3"));
        assert!(has(&advice, Backend::Surrealra1n));
        let advice = advise("iPad5,3", 0x7001, "15.8", Some("10.3.3"));
        assert!(!has(&advice, Backend::Surrealra1n));
        assert!(has(&advice, Backend::Futurerestore));
    }

    #[test]
    fn a9_and_a10_use_turdus_merula() {
        let advice = advise("iPhone8,1", 0x8000, "15.8", Some("12.4"));
        let turdus: Vec<_> = advice
            .methods
            .iter()
            .filter(|m| m.backend == Backend::TurdusMerula)
            .collect();
        assert_eq!(turdus.len(), 2);
        assert!(turdus[0].needs_blob && !turdus[0].tethered);
        assert!(!turdus[1].needs_blob && turdus[1].tethered);
        assert_eq!(advice.methods[advice.recommended.unwrap()], *turdus[0]);
        let advice = advise("iPhone9,1", 0x8010, "15.8", Some("10.2"));
        let notes = advice.methods[1].notes.join(" ");
        assert!(notes.contains("activate on iOS 10") && notes.contains("10.3.3"));
        let advice = advise("iPad7,3", 0x8011, "17.7", Some("16.1"));
        assert!(advice.methods[1].notes.join(" ").contains("cryptex1"));
    }

    #[test]
    fn a11_futurerestore_only_from_16_6() {
        let advice = advise("iPhone10,3", 0x8015, "16.7", Some("15.0"));
        assert!(!has(&advice, Backend::Futurerestore));
        assert!(has(&advice, Backend::Surrealra1n));
        let advice = advise("iPhone10,3", 0x8015, "16.7", Some("16.6"));
        assert!(has(&advice, Backend::Futurerestore));
        assert!(!has(&advice, Backend::Surrealra1n));
    }

    #[test]
    fn a12_and_a13_tethered_needs_a_board() {
        let advice = advise("iPhone11,8", 0x8020, "18.0", Some("16.0"));
        let surreal = advice.methods.last().unwrap();
        assert_eq!(surreal.backend, Backend::Surrealra1n);
        assert!(surreal.hardware.is_some() && surreal.tethered && !surreal.runs_here());
        let advice = advise("iPhone11,8", 0x8020, "18.0", Some("17.0"));
        assert!(!has(&advice, Backend::Surrealra1n));
        let advice = advise("iPhone12,8", 0x8030, "18.0", Some("13.4"));
        assert!(!has(&advice, Backend::Surrealra1n));
        let advice = advise("iPhone12,8", 0x8030, "18.0", Some("13.4.1"));
        assert!(has(&advice, Backend::Surrealra1n));
    }

    #[test]
    fn a14_and_unknown_models_only_restore_signed_versions() {
        let advice = advise("iPhone13,2", 0x8101, "18.0", Some("17.0"));
        assert_eq!(titles(&advice), ["Signed restore or update"]);
        assert_eq!(advice.recommended, None); // a downgrade with nothing to do it
        let advice = advise("AppleTV5,3", 0x7000, "15.0", None);
        assert_eq!(advice.methods.len(), 1);
        assert_eq!(
            RestoreAdvisor::analyze("x", None, None, None).recommended,
            Some(0)
        );
    }
}
