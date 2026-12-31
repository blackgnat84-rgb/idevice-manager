//! Attached devices: what is known about them, how they are found and basic commands.

mod actions;
#[cfg(test)]
pub mod fakes;
mod parse;
mod poller;
mod usb;

use std::collections::HashMap;
use std::sync::LazyLock;

pub use actions::Action;
pub use poller::{Event, Poller, Snapshot};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Recovery,
    Dfu,
    Wtf,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::Normal => "Normal",
            Mode::Recovery => "Recovery",
            Mode::Dfu => "DFU",
            Mode::Wtf => "WTF",
        }
    }
}

/// How much of a device in normal mode can be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Access {
    Ready,
    Loading,
    Locked,
    TrustPending,
    TrustDenied,
    /// The tool's own message.
    Error(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Battery {
    pub level: Option<u8>,
    pub charging: Option<bool>,
    /// Percent of the design capacity, an estimate.
    pub health: Option<u8>,
    pub cycles: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// Stays the same while the device is attached in one mode.
    pub key: String,
    pub mode: Mode,
    pub access: Access,
    pub udid: Option<String>,
    pub ecid: Option<u64>,
    pub product_type: Option<String>,
    /// Board name, such as J207AP.
    pub hardware_model: Option<String>,
    pub name: Option<String>,
    pub serial: Option<String>,
    pub ios_version: Option<String>,
    pub build: Option<String>,
    pub activation: Option<String>,
    pub battery: Option<Battery>,
    /// The exploit named by a device in pwned DFU mode.
    pub pwned: Option<String>,
    /// In DFU mode without a bootrom tag: running a pwned iBSS, as in kDFU mode.
    pub kdfu: bool,
}

impl Device {
    pub fn new(key: impl Into<String>, mode: Mode) -> Self {
        Self {
            key: key.into(),
            mode,
            access: Access::Ready,
            udid: None,
            ecid: None,
            product_type: None,
            hardware_model: None,
            name: None,
            serial: None,
            ios_version: None,
            build: None,
            activation: None,
            battery: None,
            pwned: None,
            kdfu: false,
        }
    }

    /// The marketing name, or the closest thing to it that is known.
    pub fn model_name(&self) -> &str {
        match &self.product_type {
            Some(product) => MODELS.names.get(product).unwrap_or(product),
            None => "Unknown device",
        }
    }

    /// The chip ID of the model, from the bundled board list.
    pub fn chip_id(&self) -> Option<u32> {
        let product = self.product_type.as_deref()?;
        MODELS.boards.iter().find_map(|(board, (p, _))| {
            (p == product)
                .then(|| u32::from_str_radix(board.split(':').next()?, 16).ok())
                .flatten()
        })
    }

    pub fn display_name(&self) -> &str {
        self.name.as_deref().unwrap_or(self.model_name())
    }

    pub fn mode_label(&self) -> String {
        match self.pwned {
            Some(_) => format!("Pwned {}", self.mode.label()),
            None if self.kdfu => "kDFU".into(),
            None => self.mode.label().to_string(),
        }
    }

    /// Ready to take unsigned boot files: pwned DFU or kDFU.
    pub fn exploited(&self) -> bool {
        self.mode == Mode::Dfu && (self.pwned.is_some() || self.kdfu)
    }
}

/// iPhone, iPad and iPod models as (product type, marketing name), sorted by name.
pub fn ios_models() -> Vec<(&'static str, &'static str)> {
    let mut models: Vec<_> = MODELS
        .names
        .iter()
        .filter(|(product, _)| {
            ["iPhone", "iPad", "iPod"]
                .iter()
                .any(|p| product.starts_with(p))
        })
        .map(|(product, name)| (product.as_str(), name.as_str()))
        .collect();
    models.sort_by(|a, b| a.1.cmp(b.1).then(a.0.cmp(b.0)));
    models
}

struct Models {
    /// Product type to marketing name.
    names: HashMap<String, String>,
    /// "cpid:bdid" to product type and hardware model.
    boards: HashMap<String, (String, String)>,
}

static MODELS: LazyLock<Models> = LazyLock::new(|| {
    let text = include_str!("../../../assets/models.json");
    let mut json: serde_json::Value = serde_json::from_str(text).expect("models.json is valid");
    Models {
        names: serde_json::from_value(json["names"].take()).expect("names map to strings"),
        boards: serde_json::from_value(json["boards"].take()).expect("boards map to pairs"),
    }
});
