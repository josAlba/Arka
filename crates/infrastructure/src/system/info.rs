//! Facts about this computer: friendly name and model family (the local node of the
//! schematic).
//!
//! - macOS: `scutil --get ComputerName` and `sysctl hw.model` (→ Mac mini, MacBook…).
//! - Windows: `%COMPUTERNAME%` and the family [`MacModel::WindowsPc`].
//! - Elsewhere (only built by the CI): the host name and [`MacModel::Other`].

use std::sync::{Arc, Mutex, PoisonError};

use arka_application::dto::MacModel;
use arka_application::ports::SystemInfo;

/// [`SystemInfo`] of this computer. The values are read once by [`HostSystemInfo::detect`]
/// (on macOS it runs `scutil` and `sysctl`, so call it at start-up or in `spawn_blocking`).
/// The model is shared: `detect_async` resolves unknown Apple models in the background, so
/// `system_profiler` (about a second) never delays the backend start.
#[derive(Debug, Clone)]
pub struct HostSystemInfo {
    host_name: String,
    model: Arc<Mutex<MacModel>>,
}

/// The name the adapter had while Arka only ran on macOS.
pub type MacSystemInfo = HostSystemInfo;

#[cfg(target_os = "macos")]
fn run(program: &str, args: &[&str]) -> Option<String> {
    let output = arka_engines::process::std_command(program)
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// The host name of the network stack, without `.local`.
#[cfg(unix)]
fn unix_host_name() -> Option<String> {
    nix::unistd::gethostname()
        .ok()
        .and_then(|h| h.into_string().ok())
        .map(|h| h.trim_end_matches(".local").to_owned())
        .filter(|h| !h.is_empty())
}

/// The NetBIOS name of a Windows PC (`%COMPUTERNAME%`, what the Settings app shows as
/// "Device name" up to 15 characters).
#[must_use]
pub fn windows_name(computer_name: Option<&str>) -> String {
    computer_name
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map_or_else(|| "PC".to_owned(), str::to_owned)
}

impl HostSystemInfo {
    /// Fixed values (tests, previews).
    #[must_use]
    pub fn new(host_name: impl Into<String>, model: MacModel) -> Self {
        Self {
            host_name: host_name.into(),
            model: Arc::new(Mutex::new(model)),
        }
    }

    #[cfg(target_os = "macos")]
    fn set_model(&self, model: MacModel) {
        *self.model.lock().unwrap_or_else(PoisonError::into_inner) = model;
    }

    /// The fast half of the macOS detection: the computer name and `hw.model` only.
    #[cfg(target_os = "macos")]
    fn quick() -> (String, MacModel) {
        let host_name = run("scutil", &["--get", "ComputerName"])
            .or_else(unix_host_name)
            .unwrap_or_else(|| "Mac".to_owned());
        let identifier = run("sysctl", &["-n", "hw.model"]).unwrap_or_default();
        let model = model_from_identifier(&identifier).unwrap_or(MacModel::Other);
        (host_name, model)
    }

    /// The model from `system_profiler` (about a second): only for identifiers the table
    /// does not know.
    #[cfg(target_os = "macos")]
    fn profiled_model() -> Option<MacModel> {
        run("system_profiler", &["SPHardwareDataType"])
            .as_deref()
            .and_then(model_from_profiler)
    }

    /// Reads the computer name (`scutil --get ComputerName`, falling back to the host name)
    /// and the model (`sysctl hw.model`, falling back to `system_profiler` for model
    /// identifiers this table does not know). Blocking: prefer [`Self::detect_async`].
    #[cfg(target_os = "macos")]
    #[must_use]
    pub fn detect() -> Self {
        let (host_name, model) = Self::quick();
        let info = Self::new(host_name, model);
        if model == MacModel::Other
            && let Some(profiled) = Self::profiled_model()
        {
            info.set_model(profiled);
        }
        info
    }

    /// `%COMPUTERNAME%` and [`MacModel::WindowsPc`].
    #[cfg(windows)]
    #[must_use]
    pub fn detect() -> Self {
        let name = std::env::var("COMPUTERNAME").ok();
        Self::new(windows_name(name.as_deref()), MacModel::WindowsPc)
    }

    /// The host name and [`MacModel::Other`].
    #[cfg(not(any(target_os = "macos", windows)))]
    #[must_use]
    pub fn detect() -> Self {
        #[cfg(unix)]
        let name = unix_host_name();
        #[cfg(not(unix))]
        let name = None;
        Self::new(name.unwrap_or_else(|| "PC".to_owned()), MacModel::Other)
    }

    /// [`Self::detect`] off the async runtime. On macOS an unknown model is resolved with
    /// `system_profiler` in the background: start-up does not wait for it.
    #[cfg(target_os = "macos")]
    pub async fn detect_async() -> Self {
        let (host_name, model) = tokio::task::spawn_blocking(Self::quick)
            .await
            .unwrap_or_else(|_| (fallback_name().to_owned(), MacModel::Other));
        let info = Self::new(host_name, model);
        if model == MacModel::Other {
            let shared = info.model.clone();
            tokio::spawn(async move {
                let profiled = tokio::task::spawn_blocking(Self::profiled_model)
                    .await
                    .ok()
                    .flatten();
                if let Some(profiled) = profiled {
                    *shared.lock().unwrap_or_else(PoisonError::into_inner) = profiled;
                }
            });
        }
        info
    }

    /// [`Self::detect`] off the async runtime.
    #[cfg(not(target_os = "macos"))]
    pub async fn detect_async() -> Self {
        tokio::task::spawn_blocking(Self::detect)
            .await
            .unwrap_or_else(|_| Self::new(fallback_name(), MacModel::Other))
    }
}

const fn fallback_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "Mac"
    } else {
        "PC"
    }
}

impl SystemInfo for HostSystemInfo {
    fn host_name(&self) -> String {
        self.host_name.clone()
    }

    fn model(&self) -> MacModel {
        *self.model.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Apple Silicon models report a generic `MacNN,N` identifier.
const APPLE_SILICON: &[(&str, MacModel)] = &[
    // Mac mini (M2, M2 Pro, M4, M4 Pro).
    ("Mac14,3", MacModel::MacMini),
    ("Mac14,12", MacModel::MacMini),
    ("Mac16,10", MacModel::MacMini),
    ("Mac16,11", MacModel::MacMini),
    // Mac Studio (M1 Max/Ultra, M2 Max/Ultra, M4 Max, M3 Ultra).
    ("Mac13,1", MacModel::MacStudio),
    ("Mac13,2", MacModel::MacStudio),
    ("Mac14,13", MacModel::MacStudio),
    ("Mac14,14", MacModel::MacStudio),
    ("Mac16,9", MacModel::MacStudio),
    ("Mac15,14", MacModel::MacStudio),
    // Mac Pro (M2 Ultra).
    ("Mac14,8", MacModel::MacPro),
    // iMac (M3, M4).
    ("Mac15,4", MacModel::Imac),
    ("Mac15,5", MacModel::Imac),
    ("Mac16,2", MacModel::Imac),
    ("Mac16,3", MacModel::Imac),
    // MacBook Air (M2, M3, M4).
    ("Mac14,2", MacModel::Macbook),
    ("Mac14,15", MacModel::Macbook),
    ("Mac15,12", MacModel::Macbook),
    ("Mac15,13", MacModel::Macbook),
    ("Mac16,12", MacModel::Macbook),
    ("Mac16,13", MacModel::Macbook),
    // MacBook Pro (M2 Pro/Max, M3 family, M4 family).
    ("Mac14,5", MacModel::Macbook),
    ("Mac14,6", MacModel::Macbook),
    ("Mac14,7", MacModel::Macbook),
    ("Mac14,9", MacModel::Macbook),
    ("Mac14,10", MacModel::Macbook),
    ("Mac15,3", MacModel::Macbook),
    ("Mac15,6", MacModel::Macbook),
    ("Mac15,7", MacModel::Macbook),
    ("Mac15,8", MacModel::Macbook),
    ("Mac15,9", MacModel::Macbook),
    ("Mac15,10", MacModel::Macbook),
    ("Mac15,11", MacModel::Macbook),
    ("Mac16,1", MacModel::Macbook),
    ("Mac16,5", MacModel::Macbook),
    ("Mac16,6", MacModel::Macbook),
    ("Mac16,7", MacModel::Macbook),
    ("Mac16,8", MacModel::Macbook),
];

/// `sysctl hw.model` → family. `None` for unknown identifiers.
#[must_use]
pub fn model_from_identifier(identifier: &str) -> Option<MacModel> {
    let id = identifier.trim();
    if let Some((_, model)) = APPLE_SILICON.iter().find(|(known, _)| *known == id) {
        return Some(*model);
    }
    // Older (and M1) models carry their family in the identifier.
    let prefixes = [
        ("Macmini", MacModel::MacMini),
        ("MacBook", MacModel::Macbook),
        ("iMac", MacModel::Imac),
        ("MacPro", MacModel::MacPro),
        ("MacStudio", MacModel::MacStudio),
    ];
    prefixes
        .iter()
        .find(|(prefix, _)| id.starts_with(prefix))
        .map(|(_, model)| *model)
}

/// `Model Name: Mac mini` of `system_profiler SPHardwareDataType`.
#[must_use]
pub fn model_from_profiler(output: &str) -> Option<MacModel> {
    let name = output
        .lines()
        .find_map(|l| l.trim().strip_prefix("Model Name:"))?
        .trim();
    Some(match name {
        n if n.starts_with("Mac mini") => MacModel::MacMini,
        n if n.starts_with("MacBook") => MacModel::Macbook,
        n if n.starts_with("iMac") => MacModel::Imac,
        n if n.starts_with("Mac Studio") => MacModel::MacStudio,
        n if n.starts_with("Mac Pro") => MacModel::MacPro,
        _ => MacModel::Other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_models() {
        assert_eq!(model_from_identifier("Macmini9,1"), Some(MacModel::MacMini));
        assert_eq!(
            model_from_identifier("MacBookPro18,3"),
            Some(MacModel::Macbook)
        );
        assert_eq!(
            model_from_identifier("MacBookAir10,1"),
            Some(MacModel::Macbook)
        );
        assert_eq!(model_from_identifier("iMac21,1"), Some(MacModel::Imac));
        assert_eq!(model_from_identifier("MacPro7,1"), Some(MacModel::MacPro));
        assert_eq!(model_from_identifier("Mac14,3"), Some(MacModel::MacMini));
        assert_eq!(model_from_identifier("Mac13,1"), Some(MacModel::MacStudio));
        assert_eq!(model_from_identifier("Mac99,9"), None);
        assert_eq!(
            model_from_profiler(
                "Hardware:\n\n    Hardware Overview:\n\n      Model Name: Mac Studio\n      Model Identifier: Mac13,1\n"
            ),
            Some(MacModel::MacStudio)
        );
        assert_eq!(model_from_profiler("nothing"), None);
    }

    #[test]
    fn detects_this_computer() {
        let info = HostSystemInfo::detect();
        assert!(!info.host_name().is_empty());
        #[cfg(windows)]
        assert_eq!(info.model(), MacModel::WindowsPc);
        #[cfg(target_os = "macos")]
        assert_ne!(info.model(), MacModel::WindowsPc);
        let fixed = HostSystemInfo::new("Mac mini de Ana", MacModel::MacMini);
        assert_eq!(fixed.host_name(), "Mac mini de Ana");
        assert_eq!(fixed.model(), MacModel::MacMini);
    }

    #[test]
    fn windows_names() {
        assert_eq!(windows_name(Some(" OFICINA-01 ")), "OFICINA-01");
        assert_eq!(windows_name(Some("")), "PC");
        assert_eq!(windows_name(None), "PC");
    }
}
