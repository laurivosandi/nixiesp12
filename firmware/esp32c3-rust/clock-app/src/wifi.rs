//! Bounded network discovery results shared with the Linux development UI.
use heapless::{String, Vec};
use serde::Serialize;
#[derive(Clone, Debug, Serialize)]
pub struct Network {
    pub ssid: String<32>,
    pub rssi_dbm: i8,
    pub channel: u8,
    pub secure: bool,
}
#[derive(Clone, Debug, Default, Serialize)]
pub struct Scan {
    pub networks: Vec<Network, 24>,
    pub error: String<64>,
    pub simulated: bool,
}
impl Scan {
    pub fn add(&mut self, ssid: &str, rssi_dbm: i8, channel: u8, secure: bool) {
        if ssid.is_empty() || ssid.chars().any(char::is_control) {
            return;
        }
        let Ok(ssid) = String::try_from(ssid) else {
            return;
        };
        let network = Network {
            ssid,
            rssi_dbm,
            channel,
            secure,
        };
        if let Some(old) = self
            .networks
            .iter_mut()
            .find(|old| old.ssid == network.ssid)
        {
            if network.rssi_dbm > old.rssi_dbm {
                *old = network;
            }
        } else {
            let _ = self.networks.push(network);
        }
        self.networks
            .sort_unstable_by_key(|a| core::cmp::Reverse(a.rssi_dbm));
    }
    pub fn simulated() -> Self {
        let mut scan = Self {
            simulated: true,
            ..Self::default()
        };
        scan.add("Home Wi-Fi", -42, 6, true);
        scan.add("Guest Wi-Fi", -68, 11, false);
        scan
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scan_deduplicates_and_sorts_strongest_first() {
        let mut scan = Scan::default();
        scan.add("Home", -70, 1, true);
        scan.add("Guest", -60, 6, false);
        scan.add("Home", -40, 11, true);
        scan.add("", -10, 1, false);
        scan.add("bad\nname", -10, 1, false);
        assert_eq!(scan.networks.len(), 2);
        assert_eq!(scan.networks[0].ssid, "Home");
        assert_eq!(scan.networks[0].channel, 11);
        assert!(!scan.networks[1].secure);
    }
}
