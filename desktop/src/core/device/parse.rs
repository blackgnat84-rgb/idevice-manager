//! Parsers for what the command-line tools and USB descriptors report.

use std::collections::HashMap;

use plist::{Dictionary, Value};

use super::{Access, Battery, Device, MODELS, Mode};

// -- normal mode -------------------------------------------------------------

/// Classify `ERROR: Could not connect to lockdownd: <text> (<code>)`.
/// The codes are from libimobiledevice/lockdown.h.
pub fn access_from_error(message: &str) -> Access {
    let code = message
        .trim_end()
        .strip_suffix(')')
        .and_then(|rest| rest.rsplit_once('('))
        .map(|(_, code)| code);
    match code {
        Some("-17") => Access::Locked,
        Some("-18") => Access::TrustDenied,
        Some("-19") => Access::TrustPending,
        _ => Access::Error(message.trim().to_string()),
    }
}

/// Parse XML plist output. Returns `None` unless it is a dictionary with something in it.
pub fn dictionary(lines: &[String]) -> Option<Dictionary> {
    let text = lines.join("\n");
    Value::from_reader_xml(text.as_bytes())
        .ok()?
        .into_dictionary()
        .filter(|dictionary| !dictionary.is_empty())
}

pub fn device_from_lockdown(udid: &str, values: &Dictionary) -> Device {
    let text = |key: &str| {
        values
            .get(key)
            .and_then(Value::as_string)
            .map(str::to_string)
    };
    Device {
        udid: Some(udid.to_string()),
        ecid: values
            .get("UniqueChipID")
            .and_then(Value::as_unsigned_integer),
        product_type: text("ProductType"),
        hardware_model: text("HardwareModel"),
        name: text("DeviceName"),
        serial: text("SerialNumber"),
        ios_version: text("ProductVersion"),
        build: text("BuildVersion"),
        activation: text("ActivationState"),
        ..Device::new(udid, Mode::Normal)
    }
}

/// Combine the lockdown battery domain with the battery's IORegistry entry.
pub fn battery(level: &Dictionary, registry: &Dictionary) -> Option<Battery> {
    let entry = registry
        .get("IORegistry")
        .and_then(Value::as_dictionary)
        .unwrap_or(registry);
    let nested = entry.get("BatteryData").and_then(Value::as_dictionary);
    let number = |key: &str| {
        entry
            .get(key)
            .or_else(|| nested?.get(key))
            .and_then(Value::as_unsigned_integer)
    };

    // MaxCapacity is not used: recent iOS versions report it as a flat 100.
    let current = number("NominalChargeCapacity")
        .filter(|&capacity| capacity > 0)
        .or_else(|| number("AppleRawMaxCapacity"))
        .filter(|&capacity| capacity > 0);
    let design = number("DesignCapacity").filter(|&capacity| capacity > 0);
    let health = current
        .zip(design)
        .map(|(current, design)| (current as f64 * 100. / design as f64).round().min(100.) as u8);

    let battery = Battery {
        level: level
            .get("BatteryCurrentCapacity")
            .and_then(Value::as_unsigned_integer)
            .and_then(|percent| u8::try_from(percent).ok()),
        charging: level.get("BatteryIsCharging").and_then(Value::as_boolean),
        health,
        cycles: number("CycleCount"),
    };
    (battery != Battery::default()).then_some(battery)
}

// -- recovery and DFU --------------------------------------------------------

/// Parse an iBoot USB serial string: `CPID:8010 ... SRTG:[iBoot-2696.0.0.1.33]`.
pub fn usb_serial(text: &str) -> HashMap<String, String> {
    let mut fields = HashMap::new();
    let mut rest = text.trim();
    while let Some((key, after)) = rest.split_once(':') {
        let (value, next) = match after.strip_prefix('[') {
            Some(inner) => inner.split_once(']').unwrap_or((inner, "")),
            None => after.split_once(char::is_whitespace).unwrap_or((after, "")),
        };
        fields.insert(key.trim().to_string(), value.to_string());
        rest = next;
    }
    fields
}

/// Parse `irecovery -q` output: `CPID: 0x8010` and so on.
pub fn irecovery_query(lines: &[String]) -> HashMap<String, String> {
    lines
        .iter()
        .filter_map(|line| line.split_once(':'))
        .map(|(key, value)| (key.trim().to_string(), value.trim().to_string()))
        .filter(|(_, value)| !value.is_empty() && value != "N/A")
        .collect()
}

pub fn device_from_iboot(
    mode: Mode,
    mut fields: HashMap<String, String>,
    fallback_key: String,
) -> Device {
    let hex = |key: &str| {
        let value = fields.get(key)?;
        u64::from_str_radix(value.strip_prefix("0x").unwrap_or(value), 16).ok()
    };
    let ecid = hex("ECID").filter(|&ecid| ecid != 0);
    let board = hex("CPID").zip(hex("BDID")).and_then(|(cpid, bdid)| {
        MODELS
            .boards
            .get(&format!("{cpid:04x}:{bdid:02x}"))
            .cloned()
    });
    let (product, model) = board.unzip();
    let key = ecid.map_or(fallback_key, |ecid| format!("{}:{ecid:x}", mode.label()));
    Device {
        ecid,
        product_type: product.or_else(|| fields.remove("PRODUCT")),
        hardware_model: model.or_else(|| fields.remove("MODEL")),
        serial: fields.remove("SRNM"),
        kdfu: mode == Mode::Dfu && !fields.contains_key("SRTG"),
        pwned: fields.remove("PWND"),
        ..Device::new(key, mode)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dict(entries: &[(&str, Value)]) -> Dictionary {
        entries
            .iter()
            .map(|(key, value)| (key.to_string(), value.clone()))
            .collect()
    }

    #[test]
    fn access_codes() {
        let error = |text: &str| {
            access_from_error(&format!("ERROR: Could not connect to lockdownd: {text}"))
        };
        assert_eq!(error("Password protected (-17)"), Access::Locked);
        assert_eq!(error("User denied pairing (-18)"), Access::TrustDenied);
        assert_eq!(
            error("Pairing dialog response pending (-19)"),
            Access::TrustPending
        );
        assert!(matches!(error("SSL error (-5)"), Access::Error(_)));
        assert!(matches!(access_from_error(""), Access::Error(_)));
    }

    #[test]
    fn other_output_is_not_a_dictionary() {
        for text in [
            "",
            "ERROR: nope",
            "<plist><string>x</string></plist>",
            "<plist><dict>",
        ] {
            assert!(dictionary(&[text.to_string()]).is_none(), "{text}");
        }
    }

    #[test]
    fn battery_health() {
        let level = dict(&[
            ("BatteryCurrentCapacity", 81u64.into()),
            ("BatteryIsCharging", true.into()),
        ]);
        let data = dict(&[
            ("DesignCapacity", 8000u64.into()),
            ("CycleCount", 321u64.into()),
        ]);
        let entry = dict(&[
            ("NominalChargeCapacity", 7000u64.into()),
            ("MaxCapacity", 100u64.into()),
            ("BatteryData", data.into()),
        ]);
        let registry = dict(&[("IORegistry", entry.into())]);
        let expected = Battery {
            level: Some(81),
            charging: Some(true),
            health: Some(88),
            cycles: Some(321),
        };
        assert_eq!(battery(&level, &registry), Some(expected));

        let broken = dict(&[
            ("DesignCapacity", 0u64.into()),
            ("NominalChargeCapacity", 10u64.into()),
        ]);
        assert_eq!(battery(&Dictionary::new(), &broken), None);
    }

    #[test]
    fn iboot_serial() {
        let fields = usb_serial(
            "CPID:8010 CPRV:11 BDID:08 ECID:0000000000ABCDEF IBFL:3C \
             SRTG:[iBoot-2696.0.0.1.33] PWND:[checkm8]\n",
        );
        assert_eq!(fields["SRTG"], "iBoot-2696.0.0.1.33");
        let kdfu = device_from_iboot(
            Mode::Dfu,
            usb_serial("CPID:8942 BDID:06 ECID:1"),
            "k".into(),
        );
        assert!(kdfu.kdfu && kdfu.exploited());
        let device = device_from_iboot(Mode::Dfu, fields, "usb:1-1".into());
        assert_eq!(device.product_type.as_deref(), Some("iPhone9,1"));
        assert_eq!(device.ecid, Some(0xABCDEF));
        assert_eq!(device.mode_label(), "Pwned DFU");
        // Some exploits add text to the serial, and some devices send none.
        assert_eq!(
            usb_serial("CPID:8010 PWND:[a b] X").get("PWND").unwrap(),
            "a b"
        );
        let device = device_from_iboot(Mode::Wtf, usb_serial(""), "usb:1-1".into());
        assert_eq!(
            (device.key.as_str(), device.model_name()),
            ("usb:1-1", "Unknown device")
        );
    }
}
