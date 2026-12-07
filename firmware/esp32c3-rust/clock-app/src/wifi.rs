//! Bounded network discovery results shared with the Linux development UI.
use heapless::{String, Vec};
use serde::Serialize;
/// Networks included in state events; the scan response has all of them.
pub const STREAMED: usize = 12;
/// Scan results as streamed with the state.
pub type Streamed = Scan<STREAMED>;
#[derive(Clone, Debug, Serialize)]
pub struct Network {
    pub ssid: String<32>,
    pub rssi_dbm: i8,
    pub channel: u8,
    pub secure: bool,
}
#[derive(Clone, Debug, Default, Serialize)]
pub struct Scan<const N: usize = 24> {
    pub networks: Vec<Network, N>,
    pub error: String<64>,
    pub simulated: bool,
}
impl<const N: usize> Scan<N> {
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
        } else if let Err(network) = self.networks.push(network) {
            // Full: keep the strongest N. The list is sorted, so the last is the weakest.
            if let Some(weakest) = self.networks.last_mut()
                && network.rssi_dbm > weakest.rssi_dbm
            {
                *weakest = network;
            }
        }
        self.networks
            .sort_unstable_by_key(|a| core::cmp::Reverse(a.rssi_dbm));
    }
    /// The channel for the setup network: the saved network's, so joining it later does not
    /// move the setup network, or else the loudest one heard, which is most likely the
    /// network the user is about to pick.
    pub fn setup_channel(&self, ssid: &str) -> Option<u8> {
        let saved = self
            .networks
            .iter()
            .find(|n| !ssid.is_empty() && n.ssid == ssid);
        saved
            .or(self.networks.first())
            .map(|n| n.channel)
            .filter(|c| (1..=13).contains(c))
    }
    /// The strongest networks only, as streamed with the state.
    pub fn streamed(&self) -> Streamed {
        Streamed {
            networks: self.networks.iter().take(STREAMED).cloned().collect(),
            error: self.error.clone(),
            simulated: self.simulated,
        }
    }
}
impl Scan {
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
    fn full_scan_keeps_the_strongest_networks() {
        let mut scan = <Scan>::default();
        // Weakest first, so later networks must displace earlier ones.
        for i in 0..40i8 {
            let mut ssid = heapless::String::<32>::new();
            core::fmt::Write::write_fmt(&mut ssid, format_args!("net{i}")).unwrap();
            scan.add(&ssid, -100 + i, 1, true);
        }
        assert_eq!(scan.networks.len(), 24);
        assert_eq!(scan.networks[0].rssi_dbm, -61);
        assert_eq!(scan.networks[23].rssi_dbm, -84);
        let streamed = scan.streamed();
        assert_eq!(streamed.networks.len(), super::STREAMED);
        assert_eq!(streamed.networks[11].rssi_dbm, -72);
    }
    #[test]
    fn scan_deduplicates_and_sorts_strongest_first() {
        let mut scan = <Scan>::default();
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
    #[test]
    fn setup_channel_follows_the_saved_network_or_the_loudest() {
        let mut scan = <Scan>::default();
        assert_eq!(scan.setup_channel(""), None);
        scan.add("Neighbour", -40, 11, true);
        scan.add("Home", -70, 6, true);
        assert_eq!(scan.setup_channel(""), Some(11));
        assert_eq!(scan.setup_channel("Home"), Some(6));
        assert_eq!(scan.setup_channel("Elsewhere"), Some(11));
    }
}
