//! Run conditions (SDD §10.13, RF-52): when a scheduled copy may start on this computer.
//!
//! The general values live in Ajustes; a task may override them. When a scheduled copy fires
//! and a condition is not met the run is **deferred**, not failed: the scheduler checks again
//! every 5 minutes until the conditions hold or the next fire comes.

use crate::shared::DomainError;

/// How the network this computer uses now is billed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum NetworkCost {
    /// Unknown (no network, or the system does not say): never blocks a copy.
    #[default]
    Unknown,
    /// Flat rate (Ethernet, home Wi-Fi).
    Unmetered,
    /// Metered or constrained (mobile data, a hotspot, Low Data Mode, a metered Wi-Fi).
    Metered,
}

/// What the computer says about its power and network at one moment.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PowerState {
    /// `None`: no battery (a desktop) or unknown → "solo con corriente" is met.
    pub on_battery: Option<bool>,
    pub network: NetworkCost,
    /// The Wi-Fi network (`None`: wired, no Wi-Fi or not readable).
    pub ssid: Option<String>,
}

/// A condition that is not met (the line shows "Esperando corriente" / "Esperando otra red").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnmetCondition {
    /// Running on battery with "solo con corriente".
    OnBattery,
    /// On a metered or constrained network with "no en redes de uso medido".
    MeteredNetwork,
    /// Not on one of the allowed Wi-Fi networks.
    OtherNetwork,
}

impl UnmetCondition {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OnBattery => "on_battery",
            Self::MeteredNetwork => "metered_network",
            Self::OtherNetwork => "other_network",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "on_battery" => Some(Self::OnBattery),
            "metered_network" => Some(Self::MeteredNetwork),
            "other_network" => Some(Self::OtherNetwork),
            _ => None,
        }
    }
}

/// When a scheduled copy may start.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RunConditions {
    ac_power_only: bool,
    avoid_metered: bool,
    /// Allowed Wi-Fi networks (empty: any network).
    ssids: Vec<String>,
}

impl RunConditions {
    pub const MAX_SSIDS: usize = 16;
    pub const MAX_SSID_LEN: usize = 32;

    /// No condition at all.
    pub const NONE: Self = Self {
        ac_power_only: false,
        avoid_metered: false,
        ssids: Vec::new(),
    };

    /// SSIDs of 1..=32 bytes, at most 16, without repeats (kept in the given order).
    pub fn new(
        ac_power_only: bool,
        avoid_metered: bool,
        ssids: Vec<String>,
    ) -> Result<Self, DomainError> {
        if ssids.len() > Self::MAX_SSIDS {
            return Err(DomainError::invalid("ssids", "at most 16 networks"));
        }
        let mut unique: Vec<String> = Vec::with_capacity(ssids.len());
        for ssid in ssids {
            if ssid.is_empty() || ssid.len() > Self::MAX_SSID_LEN {
                return Err(DomainError::invalid(
                    "ssids",
                    "a network name has 1 to 32 bytes",
                ));
            }
            if ssid.chars().any(char::is_control) {
                return Err(DomainError::invalid(
                    "ssids",
                    "a network name has no control characters",
                ));
            }
            if !unique.contains(&ssid) {
                unique.push(ssid);
            }
        }
        Ok(Self {
            ac_power_only,
            avoid_metered,
            ssids: unique,
        })
    }

    #[must_use]
    pub const fn ac_power_only(&self) -> bool {
        self.ac_power_only
    }

    #[must_use]
    pub const fn avoid_metered(&self) -> bool {
        self.avoid_metered
    }

    #[must_use]
    pub fn ssids(&self) -> &[String] {
        &self.ssids
    }

    /// Whether any condition is set.
    #[must_use]
    pub fn is_restrictive(&self) -> bool {
        self.ac_power_only || self.avoid_metered || !self.ssids.is_empty()
    }

    /// The first condition `state` does not meet (power, then cost, then network).
    /// Unknowns never block, except the Wi-Fi network when there is a list: a computer that
    /// cannot say which network it is on is not on an allowed one.
    #[must_use]
    pub fn check(&self, state: &PowerState) -> Option<UnmetCondition> {
        if self.ac_power_only && state.on_battery == Some(true) {
            return Some(UnmetCondition::OnBattery);
        }
        if self.avoid_metered && state.network == NetworkCost::Metered {
            return Some(UnmetCondition::MeteredNetwork);
        }
        if !self.ssids.is_empty() {
            let allowed = state
                .ssid
                .as_ref()
                .is_some_and(|ssid| self.ssids.iter().any(|s| s == ssid));
            if !allowed {
                return Some(UnmetCondition::OtherNetwork);
            }
        }
        None
    }
}

impl Default for RunConditions {
    /// "Solo con corriente" on (it only matters on a laptop), the rest off.
    fn default() -> Self {
        Self {
            ac_power_only: true,
            avoid_metered: false,
            ssids: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(on_battery: Option<bool>, network: NetworkCost, ssid: Option<&str>) -> PowerState {
        PowerState {
            on_battery,
            network,
            ssid: ssid.map(str::to_owned),
        }
    }

    #[test]
    fn power_cost_and_network_in_order() {
        let c = RunConditions::new(true, true, vec!["Casa".into(), "Casa".into()]).unwrap();
        assert_eq!(c.ssids(), ["Casa"], "repeats dropped");
        assert_eq!(
            c.check(&state(Some(true), NetworkCost::Metered, None)),
            Some(UnmetCondition::OnBattery)
        );
        assert_eq!(
            c.check(&state(Some(false), NetworkCost::Metered, Some("Casa"))),
            Some(UnmetCondition::MeteredNetwork)
        );
        assert_eq!(
            c.check(&state(Some(false), NetworkCost::Unmetered, Some("Bar"))),
            Some(UnmetCondition::OtherNetwork)
        );
        assert_eq!(
            c.check(&state(None, NetworkCost::Unknown, None)),
            Some(UnmetCondition::OtherNetwork),
            "an unknown network is not an allowed one"
        );
        assert_eq!(
            c.check(&state(Some(false), NetworkCost::Unmetered, Some("Casa"))),
            None
        );
    }

    #[test]
    fn unknowns_never_block_and_defaults() {
        let d = RunConditions::default();
        assert!(d.ac_power_only() && !d.avoid_metered());
        assert_eq!(d.check(&state(None, NetworkCost::Metered, None)), None);
        assert_eq!(
            d.check(&state(Some(true), NetworkCost::Unknown, None)),
            Some(UnmetCondition::OnBattery)
        );
        assert!(!RunConditions::NONE.is_restrictive());
        assert_eq!(
            RunConditions::NONE.check(&state(Some(true), NetworkCost::Metered, None)),
            None
        );
    }

    #[test]
    fn validation() {
        assert!(RunConditions::new(false, false, vec![String::new()]).is_err());
        assert!(RunConditions::new(false, false, vec!["x".repeat(33)]).is_err());
        assert!(
            RunConditions::new(false, false, (0..17).map(|i| i.to_string()).collect()).is_err()
        );
        for u in [
            UnmetCondition::OnBattery,
            UnmetCondition::MeteredNetwork,
            UnmetCondition::OtherNetwork,
        ] {
            assert_eq!(UnmetCondition::parse(u.as_str()), Some(u));
        }
    }
}
