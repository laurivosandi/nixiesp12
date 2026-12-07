use crate::{APP, CLOCK, app_changed, now_ms};
use clock_app::{
    Credentials, Join,
    captive::{self, ADDRESS},
    http::{self, Request},
};
use core::{mem::MaybeUninit, ptr::addr_of_mut};
use embassy_executor::Spawner;
use embassy_net::{
    Config, IpEndpoint, Ipv4Address, Ipv4Cidr, Runner, Stack, StackResources, StaticConfigV4,
    dns::DnsQueryType,
    tcp::TcpSocket,
    udp::{PacketMetadata, UdpSocket},
};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use embedded_io_async::Write;
use esp_radio::wifi::{
    AuthenticationMethod, Interface, PowerSaveMode, WifiController,
    ap::AccessPointConfig,
    sta::{ScanMethod, StationConfig},
};
use portable_atomic::{AtomicUsize, Ordering};
use static_cell::StaticCell;

static STA_EVENTS: AtomicUsize = AtomicUsize::new(0);
static AP_EVENTS: AtomicUsize = AtomicUsize::new(0);
/// The newest live stream of each client address. A reloaded page opens a new stream while
/// the old one lingers until its connection times out, holding a handler and a work buffer:
/// a stream that is no longer its client's newest ends itself. Clients are told apart by
/// address, so two devices never cut each other's stream.
/// A stream's client: whether it is on the setup network, whose addresses may repeat on the
/// home network, and its address.
type Peer = (bool, embassy_net::IpAddress);
static NEWEST_STREAM: embassy_sync::blocking_mutex::Mutex<
    CriticalSectionRawMutex,
    core::cell::RefCell<heapless::Vec<(Peer, u32), WORKERS>>,
> = embassy_sync::blocking_mutex::Mutex::new(core::cell::RefCell::new(heapless::Vec::new()));
static STREAM_SERIAL: portable_atomic::AtomicU32 = portable_atomic::AtomicU32::new(0);

/// Register a new stream from `peer`; returns its serial for `is_newest`.
fn newest_stream(peer: Option<Peer>) -> u32 {
    let serial = STREAM_SERIAL.fetch_add(1, Ordering::Relaxed) + 1;
    if let Some(peer) = peer {
        NEWEST_STREAM.lock(|streams| {
            let mut streams = streams.borrow_mut();
            if let Some(entry) = streams.iter_mut().find(|(ip, _)| *ip == peer) {
                entry.1 = serial;
            } else {
                if streams.is_full() {
                    streams.remove(0);
                }
                let _ = streams.push((peer, serial));
            }
        });
    }
    serial
}

fn is_newest(peer: Option<Peer>, serial: u32) -> bool {
    let Some(peer) = peer else { return true };
    NEWEST_STREAM.lock(|streams| {
        streams
            .borrow()
            .iter()
            .find(|(ip, _)| *ip == peer)
            .is_none_or(|(_, newest)| *newest == serial)
    })
}
/// Modem sleep holds every reply until the next beacon, so a page load's parallel
/// connections keep the few HTTP workers busy and further connections are refused. The
/// radio therefore stays awake while the web UI is in use and sleeps once it is idle.
static LAST_REQUEST_MS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static REQUEST: embassy_sync::signal::Signal<
    embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex,
    (),
> = embassy_sync::signal::Signal::new();
const AWAKE_AFTER_REQUEST_MS: u32 = 15_000;
pub async fn start(spawner: Spawner, device: esp_hal::peripherals::WIFI<'static>) {
    let radio = esp_radio::wifi::ControllerConfig::default()
        .with_country_info(esp_radio::wifi::CountryInfo::from(*b"EE"))
        .with_static_rx_buf_num(4)
        .with_dynamic_rx_buf_num(8)
        .with_dynamic_tx_buf_num(8)
        .with_rx_ba_win(4);
    let (controller, interfaces) = esp_radio::wifi::new(device, radio).unwrap();
    let rng = esp_hal::rng::Rng::new();
    let seed = ((rng.random() as u64) << 32) | rng.random() as u64;
    static STATION: StaticCell<StackResources<16>> = StaticCell::new();
    static AP: StaticCell<StackResources<10>> = StaticCell::new();
    // The Wi-Fi task sets the DHCP hostname from the clock's name before connecting.
    let (station, runner) = embassy_net::new(
        interfaces.station,
        Config::dhcpv4(Default::default()),
        STATION.init(StackResources::new()),
        seed,
    );
    let (ap, ap_runner) = embassy_net::new(
        interfaces.access_point,
        Config::ipv4_static(StaticConfigV4 {
            address: Ipv4Cidr::new(Ipv4Address::from(ADDRESS), 24),
            gateway: None,
            dns_servers: Default::default(),
        }),
        AP.init(StackResources::new()),
        seed ^ 0x12345678,
    );
    spawner.spawn(net_runner(runner).unwrap());
    spawner.spawn(net_runner(ap_runner).unwrap());
    for i in 0..WORKERS {
        let _ = FREE.try_send(i);
    }
    for _ in 0..STATION_QUEUE {
        spawner.spawn(http_connection(station, false).unwrap());
    }
    for _ in 0..AP_QUEUE {
        spawner.spawn(http_connection(ap, true).unwrap());
    }
    spawner.spawn(wifi(controller, station).unwrap());
    spawner.spawn(dhcp(ap).unwrap());
    spawner.spawn(captive_dns(ap).unwrap());
    spawner.spawn(sntp(station).unwrap());
    spawner.spawn(crate::weather::worker(station).unwrap());
}
#[embassy_executor::task(pool_size = 2)]
async fn net_runner(mut runner: Runner<'static, Interface<'static>>) -> ! {
    runner.run().await
}
/// The transmit power cap in force, in 0.25 dBm (see `clock_app::Radio`).
static TX_POWER: portable_atomic::AtomicU8 = portable_atomic::AtomicU8::new(34);
/// Cap transmit power; every radio restart resets it, so `apply` calls this too.
fn cap_power(controller: &mut WifiController<'static>, qdbm: u8) {
    TX_POWER.store(qdbm, Ordering::Relaxed);
    match controller.set_max_tx_power(qdbm as i8) {
        Ok(()) => log::info!(
            "Wi-Fi: transmit power capped at {} dBm",
            clock_app::Dbm(qdbm)
        ),
        Err(e) => log::warn!("Wi-Fi: transmit power cap failed: {e:?}"),
    }
}
/// Apply a radio configuration, then the transmit power cap (reset by every restart).
fn apply(
    controller: &mut WifiController<'static>,
    config: &esp_radio::wifi::Config,
) -> Result<(), esp_radio::wifi::WifiError> {
    controller.set_config(config)?;
    // An access point must listen all the time; modem sleep is only for a plain station.
    if matches!(config, esp_radio::wifi::Config::AccessPointStation(..)) {
        let _ = controller.set_power_saving(PowerSaveMode::None);
    }
    cap_power(controller, TX_POWER.load(Ordering::Relaxed));
    // Probe requests are masked by default; the setup network logs them (see `pause`).
    unsafe extern "C" {
        fn esp_wifi_set_event_mask(mask: u32) -> i32;
    }
    unsafe { esp_wifi_set_event_mask(0) };
    Ok(())
}
/// `ssid` names the setup AP: the clock's DHCP hostname, so both names match.
fn configuration(
    credentials: &Credentials,
    ap: bool,
    ssid: &str,
    channel: u8,
) -> esp_radio::wifi::Config {
    let access = AccessPointConfig::default()
        .with_ssid(ssid)
        .with_channel(channel)
        .with_password(captive::AP_PASSWORD.into())
        .with_auth_method(AuthenticationMethod::Wpa2Personal)
        .with_max_connections(4);
    if credentials.ssid.is_empty() {
        return esp_radio::wifi::Config::AccessPointStation(StationConfig::default(), access);
    }
    // Scan every channel and join the strongest access point with this name; the default
    // (fast) scan joins the first one it hears, which on a network with several access
    // points may be a distant one. Fast roaming (802.11r/k/v) is off in this driver and
    // not configurable; a clock that never moves does not need it. WPA2 is the minimum the
    // driver accepts; it offers PMF and SAE, so WPA3 networks should join too.
    let station = StationConfig::default()
        .with_scan_method(ScanMethod::AllChannels)
        .with_failure_retry_cnt(2)
        .with_ssid(credentials.ssid.as_str())
        .with_password(credentials.password.as_str().into())
        .with_auth_method(if credentials.password.is_empty() {
            AuthenticationMethod::None
        } else {
            AuthenticationMethod::Wpa2Personal
        });
    if ap {
        esp_radio::wifi::Config::AccessPointStation(station, access)
    } else {
        esp_radio::wifi::Config::Station(station)
    }
}
#[embassy_executor::task]
async fn wifi(mut controller: WifiController<'static>, stack: Stack<'static>) {
    let mut applied: Option<Credentials> = None;
    let mut ap = false;
    let mut failures = 0u32;
    // The setup AP starts if the clock has had no address within 3 minutes of boot (see
    // `setup_due`). Once it has had one, it stays a client and keeps reconnecting.
    let mut joined = false;
    let mut saving = false;
    // After joining from setup, the AP stays up this long so the setup page can show the
    // clock's new address and hand the browser over to it.
    const HANDOFF: Duration = Duration::from_secs(300);
    let mut ap_until: Option<Instant> = None;
    // The setup network's channel, and the networks last heard, to choose it from.
    let mut channel = 1u8;
    let mut heard = <clock_app::wifi::Scan>::default();
    let mut last_bssid: Option<[u8; 6]> = None;
    let mut probes = Probes::new();
    let mut next_link_log = Instant::now();
    let mac = esp_hal::efuse::base_mac_address();
    let mac = [mac.as_bytes()[3], mac.as_bytes()[4], mac.as_bytes()[5]];
    let mut hostname = heapless::String::<32>::new();
    loop {
        crate::woke(crate::Task::Wifi);
        // A renamed clock renews its DHCP lease under the new hostname.
        let wanted = {
            let mut g = APP.lock().await;
            let app = g.as_mut().unwrap();
            let wanted = clock_app::hostname(&app.settings.config.name, mac);
            app.health.hostname = wanted.clone();
            wanted
        };
        if wanted != hostname {
            log::info!("DHCP hostname {wanted}");
            let mut dhcp = embassy_net::DhcpConfig::default();
            dhcp.hostname = Some(wanted.clone());
            stack.set_config_v4(embassy_net::ConfigV4::Dhcp(dhcp));
            hostname = wanted;
        }
        let (credentials, power, power_save, verified) = {
            let g = APP.lock().await;
            let app = g.as_ref().unwrap();
            (
                app.settings.credentials.clone(),
                app.tx_power_qdbm(),
                app.radio().power_save,
                app.settings.wifi_verified,
            )
        };
        // A new cap (on trial from the page, kept, or reverted) applies at once. Before the
        // first configuration it is only recorded, for `apply`.
        if power != TX_POWER.load(Ordering::Relaxed) {
            if applied.is_some() {
                cap_power(&mut controller, power);
            } else {
                TX_POWER.store(power, Ordering::Relaxed);
            }
        }
        if applied.as_ref() != Some(&credentials) {
            // Credentials entered on the setup AP keep it up until the handoff ends. Saving
            // restarts the radio anyway, so the setup network moves to the saved network's
            // channel now, and joining it later does not move it again.
            let opening = !ap && credentials.ssid.is_empty();
            // Credentials never proven by a time sync (just entered, or a boot after a
            // failed setup): the setup network stays available alongside the attempts.
            if !ap && !verified && !credentials.ssid.is_empty() {
                log::info!(
                    "Wi-Fi: \"{}\" not verified yet; setup AP stays up",
                    credentials.ssid
                );
            }
            ap = ap || credentials.ssid.is_empty() || !verified;
            ap_until = None;
            if ap && !opening {
                channel = heard.setup_channel(&credentials.ssid).unwrap_or(channel);
            }
            if let Err(e) = apply(
                &mut controller,
                &configuration(&credentials, ap, &hostname, channel),
            ) {
                log::warn!("Wi-Fi configuration failed: {e:?}");
                Timer::after_secs(2).await;
                continue;
            }
            if opening {
                // Nobody is on the setup network yet: listen first, then settle its channel.
                heard = survey(&mut controller).await;
                if heard.networks.is_empty() {
                    // Right after the radio starts, the first scan can come back empty.
                    Timer::after_secs(2).await;
                    heard = survey(&mut controller).await;
                }
                crate::scan::complete(heard.clone()).await;
                if let Some(best) = heard.setup_channel("")
                    && best != channel
                {
                    channel = best;
                    if let Err(e) = apply(
                        &mut controller,
                        &configuration(&credentials, ap, &hostname, channel),
                    ) {
                        log::warn!("Wi-Fi configuration failed: {e:?}");
                    }
                }
            }
            applied = Some(credentials.clone());
            failures = 0;
            // For serial triage. The password itself is never logged.
            if credentials.ssid.is_empty() {
                log::info!("Wi-Fi: no network saved");
            } else {
                log::info!(
                    "Wi-Fi: saved network {:?} ({} bytes), {}",
                    credentials.ssid.as_str(),
                    credentials.ssid.len(),
                    if credentials.password.is_empty() {
                        "open (no password)"
                    } else {
                        "with password"
                    }
                );
            }
            set_join(
                if credentials.ssid.is_empty() {
                    Join::Idle
                } else {
                    Join::Connecting
                },
                Some(0),
            )
            .await;
            if ap {
                log::info!(
                    "Setup AP {} on channel {}, {}",
                    hostname,
                    channel,
                    captive::URL
                );
            }
        }
        if crate::scan::requested() {
            heard = survey(&mut controller).await;
            crate::scan::complete(heard.clone()).await;
        }
        if credentials.ssid.is_empty() {
            pause(&controller, ap, &mut probes).await;
            continue;
        }
        if !controller.is_connected() {
            {
                let mut g = APP.lock().await;
                let a = g.as_mut().unwrap();
                a.health.connected = false;
                a.health.rssi_dbm = None;
                a.health.channel = None;
                a.health.ip.clear();
                a.health.reconnects += 1;
                // Keep a failure's reason on show while retrying; it changes once this
                // attempt ends.
                let join = match a.health.join {
                    Join::Idle | Join::Joined | Join::Addressing => Join::Connecting,
                    other => other,
                };
                a.set_join(join, Some(a.health.join_attempts + 1));
            }
            app_changed();
            log::info!(
                "Wi-Fi: joining {:?}, attempt {}{}",
                credentials.ssid.as_str(),
                failures + 1,
                if ap { ", setup AP up" } else { "" }
            );
            let started = Instant::now();
            let result = with_timeout(Duration::from_secs(20), controller.connect_async()).await;
            let took = started.elapsed().as_millis();
            if !matches!(result, Ok(Ok(_))) {
                let outcome = match &result {
                    Err(_) => {
                        log::warn!("Wi-Fi: no result within 20 s");
                        Join::Timeout
                    }
                    Ok(Err(esp_radio::wifi::WifiError::Disconnected(info))) => {
                        log::warn!(
                            "Wi-Fi: join failed after {took} ms: {:?} from {} at {} dBm",
                            info.reason,
                            Mac(&info.bssid),
                            info.rssi
                        );
                        join_failure(info.reason)
                    }
                    Ok(Err(e)) => {
                        log::warn!("Wi-Fi: join failed after {took} ms: {e:?}");
                        Join::Failed
                    }
                    Ok(Ok(_)) => unreachable!(),
                };
                let wait = clock_app::join_retry_seconds(failures + 1, ap);
                log::info!("Wi-Fi: {}; next attempt in {wait} s", outcome.label());
                set_join(outcome, None).await;
                failures += 1;
                if setup_due(joined, ap) {
                    // A failed attempt may leave the driver busy; retry on the next failure.
                    let _ =
                        with_timeout(Duration::from_secs(2), controller.disconnect_async()).await;
                    ap = start_setup(
                        &mut controller,
                        &credentials,
                        &hostname,
                        &mut channel,
                        &mut heard,
                    )
                    .await;
                }
                // New credentials or a scan request end the wait.
                let wait = clock_app::join_retry_seconds(failures, ap);
                let until = Instant::now() + Duration::from_secs(wait);
                while Instant::now() < until && !crate::scan::pending() {
                    // Still alive while waiting: the heartbeat's watchdog follows this task.
                    crate::woke(crate::Task::Wifi);
                    if APP.lock().await.as_ref().unwrap().settings.credentials != credentials {
                        break;
                    }
                    Timer::after_secs(1).await;
                }
                continue;
            }
            if let Ok(Ok(info)) = &result {
                log::info!(
                    "Wi-Fi: associated with {} on channel {} ({:?}) in {took} ms; waiting for DHCP",
                    Mac(&info.bssid),
                    info.channel,
                    info.authmode
                );
            }
            failures = 0;
            set_join(Join::Addressing, None).await;
            // The driver starts without power saving; the check below enables it when idle.
            saving = false;
        }
        if ap && ap_until.is_some_and(|until| Instant::now() >= until) {
            // Changing mode restarts the radio and drops the station too; it reconnects on
            // the next pass. On failure, retry each pass.
            match apply(
                &mut controller,
                &configuration(&credentials, false, &hostname, channel),
            ) {
                Ok(()) => {
                    ap = false;
                    ap_until = None;
                    log::info!("Setup AP closed");
                }
                Err(e) => log::warn!("Closing setup AP failed: {e:?}"),
            }
            continue;
        }
        // Modem sleep, only if turned on in the settings (off by default): the radio wakes for
        // each DTIM beacon instead of listening all the time, and runs cooler. Keep it awake
        // while HTTP requests are coming in.
        let idle = power_save
            && (crate::now_ms() as u32).wrapping_sub(LAST_REQUEST_MS.load(Ordering::Relaxed))
                >= AWAKE_AFTER_REQUEST_MS;
        if !ap && controller.is_connected() && idle != saving {
            let mode = if idle {
                PowerSaveMode::Minimum
            } else {
                PowerSaveMode::None
            };
            match controller.set_power_saving(mode) {
                Ok(()) => saving = idle,
                Err(e) => log::warn!("Wi-Fi power saving unavailable: {e:?}"),
            }
        }
        // Associated but without an address (DHCP failing) is not joined either: the setup AP
        // still starts on time.
        if stack.config_v4().is_none() && setup_due(joined, ap) {
            log::warn!("Wi-Fi associated but no address; starting setup AP");
            ap = start_setup(
                &mut controller,
                &credentials,
                &hostname,
                &mut channel,
                &mut heard,
            )
            .await;
            continue;
        }
        if let Some(config) = stack.config_v4() {
            joined = true;
            // The handoff starts once the clock has an address to hand the browser over to.
            // Unverified credentials keep it up until a time sync proves them.
            if ap && ap_until.is_none() && verified {
                ap_until = Some(Instant::now() + HANDOFF);
                log::info!("Joined; setup AP stays up for {} s", HANDOFF.as_secs());
            }
            // The access point in use. Signal is from the last beacon received: about ten a
            // second awake, one per DTIM asleep.
            let link = controller.ap_info().ok();
            let mut g = APP.lock().await;
            let app = g.as_mut().unwrap();
            let fresh = !app.health.connected;
            if fresh {
                app.set_join(Join::Joined, Some(0));
                app_changed();
            }
            app.health.connected = true;
            match &link {
                Some(info) => {
                    let dbm = info.signal_strength.min(0);
                    app.health.rssi_dbm = Some(dbm);
                    app.health.rssi.record(dbm);
                    app.health.channel = Some(info.channel);
                }
                None => {
                    app.health.rssi_dbm = None;
                    app.health.channel = None;
                }
            }
            // On joining, on a change of access point, and once a minute.
            let bssid = link.as_ref().map(|i| i.bssid);
            if fresh || bssid != last_bssid || Instant::now() >= next_link_log {
                log::info!(
                    "Wi-Fi {}: {} via {} channel {} {} dBm",
                    if fresh {
                        "connected"
                    } else if bssid != last_bssid {
                        "moved"
                    } else {
                        "link"
                    },
                    config.address.address(),
                    Mac(&bssid.unwrap_or_default()),
                    app.health.channel.unwrap_or(0),
                    app.health.rssi_dbm.unwrap_or(0)
                );
                last_bssid = bssid;
                next_link_log = Instant::now() + Duration::from_secs(60);
            }
            use core::fmt::Write;
            app.health.ip.clear();
            let _ = write!(&mut app.health.ip, "{}", config.address.address());
        }
        pause(&controller, ap, &mut probes).await;
    }
}
/// Scan every channel for networks, for the page's list and the setup network's channel.
async fn survey(controller: &mut WifiController<'static>) -> clock_app::wifi::Scan {
    let mut scan = <clock_app::wifi::Scan>::default();
    match with_timeout(
        Duration::from_secs(8),
        controller.scan_async(
            &esp_radio::wifi::scan::ScanConfig::default()
                .with_max(24)
                // Listen for beacons rather than ask: active probing needs a clean transmitter,
                // and 10 to 20 ms per channel misses networks. Beacons come every ~100 ms.
                .with_scan_type(esp_radio::wifi::scan::ScanTypeConfig::Passive(
                    esp_hal::time::Duration::from_millis(120),
                )),
        ),
    )
    .await
    {
        Ok(Ok(networks)) => {
            for network in networks {
                scan.add(
                    network.ssid.as_str(),
                    network.signal_strength,
                    network.channel,
                    network.auth_method != Some(AuthenticationMethod::None),
                );
            }
        }
        Ok(Err(_)) => {
            let _ = scan
                .error
                .push_str("Scan failed. Try again or enter a hidden network name.");
        }
        Err(_) => {
            let _ = scan.error.push_str("Scan timed out. Try again shortly.");
        }
    }
    log::info!(
        "Wi-Fi scan: {} networks{}{}",
        scan.networks.len(),
        if scan.error.is_empty() { "" } else { ": " },
        scan.error.as_str()
    );
    for n in &scan.networks {
        log::info!(
            "  {:?} channel {} {} dBm{}",
            n.ssid.as_str(),
            n.channel,
            n.rssi_dbm,
            if n.secure { "" } else { " open" }
        );
    }
    scan
}
/// A MAC address as text, for the log.
pub(crate) struct Mac<'a>(pub &'a [u8]);
impl core::fmt::Display for Mac<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        for (i, b) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(":")?;
            }
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}
/// Devices whose probe requests were logged lately, so each shows once per 10 s.
type Probes = heapless::Vec<([u8; 6], u64), 8>;
/// Wait up to a second for a request to act. While the setup network is up, log phones
/// probing for it, joining and leaving it meanwhile.
async fn pause(controller: &WifiController<'static>, ap: bool, probes: &mut Probes) {
    use embassy_futures::select::{Either, select};
    use esp_radio::wifi::event::EventInfo;
    let events = if ap {
        controller.subscribe().ok()
    } else {
        None
    };
    let Some(mut events) = events else {
        let _ = with_timeout(Duration::from_secs(1), REQUEST.wait()).await;
        return;
    };
    let until = Instant::now() + Duration::from_secs(1);
    loop {
        let next = select(REQUEST.wait(), events.next_event_pure());
        let Ok(Either::Second(event)) = embassy_time::with_deadline(until, next).await else {
            return;
        };
        match event {
            EventInfo::AccessPointProbeRequestReceived { rssi, mac } => {
                let now = now_ms();
                probes.retain(|(_, at)| now.saturating_sub(*at) < 10_000);
                if !probes.iter().any(|(m, _)| *m == mac) && probes.push((mac, now)).is_ok() {
                    log::info!("Setup AP: probe from {} at {rssi} dBm", Mac(&mac));
                }
            }
            EventInfo::AccessPointStationConnected { mac, .. } => {
                log::info!("Setup AP: {} joined", Mac(&mac))
            }
            EventInfo::AccessPointStationDisconnected { mac, reason, .. } => {
                // IEEE 802.11 reason code: 15 is a 4-way handshake timeout (often a wrong
                // password), 8 a station leaving.
                log::info!("Setup AP: {} left (reason {reason})", Mac(&mac))
            }
            _ => {}
        }
    }
}
/// Record how joining stands, optionally resetting the attempt count, and tell the page.
async fn set_join(join: Join, attempts: Option<u32>) {
    APP.lock().await.as_mut().unwrap().set_join(join, attempts);
    app_changed();
}
/// What the user can do about a failed join, from the driver's reason code.
fn join_failure(reason: esp_radio::wifi::DisconnectReason) -> Join {
    use esp_radio::wifi::DisconnectReason as R;
    match reason {
        R::NoAccessPointFound | R::NoAccessPointFoundInRssiThreshold | R::BeaconTimeout => {
            Join::NotFound
        }
        R::NoAccessPointFoundWithCompatibleSecurity
        | R::NoAccessPointFoundInAuthmodeThreshold
        | R::AkmpInvalid
        | R::BadCipherOrAkm
        | R::CipherSuiteRejected
        | R::PairwiseCipherInvalid
        | R::GroupCipherInvalid => Join::Unsupported,
        R::AuthenticationFailed
        | R::FourWayHandshakeTimeout
        | R::HandshakeTimeout
        | R::MicFailure
        | R::_802_1xAuthenticationFailed => Join::WrongPassword,
        R::Timeout | R::AssociationComebackTimeTooLong | R::SaQueryTimeout => Join::Timeout,
        _ => Join::Failed,
    }
}
/// Whether the setup AP is due: the clock has had no address since boot, and has tried
/// for long enough.
fn setup_due(joined: bool, ap: bool) -> bool {
    const SETUP_AFTER: Duration = Duration::from_secs(180);
    !joined && !ap && Instant::now() >= Instant::from_secs(0) + SETUP_AFTER
}
/// Switch to station plus setup AP; true if the AP is up.
async fn start_setup(
    controller: &mut WifiController<'static>,
    credentials: &Credentials,
    ssid: &str,
    channel: &mut u8,
    heard: &mut clock_app::wifi::Scan,
) -> bool {
    *heard = survey(controller).await;
    crate::scan::complete(heard.clone()).await;
    *channel = heard.setup_channel(&credentials.ssid).unwrap_or(*channel);
    match apply(
        controller,
        &configuration(credentials, true, ssid, *channel),
    ) {
        Ok(()) => {
            log::info!("Setup AP {ssid} on channel {channel}, {}", captive::URL);
            true
        }
        Err(e) => {
            log::warn!("Setup AP failed: {e:?}");
            false
        }
    }
}
struct StreamPermit(&'static AtomicUsize);
impl Drop for StreamPermit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}
/// Connections wait in a queue of listening sockets until one of the shared work buffers is
/// free, instead of being refused. The TCP stack has no accept backlog: a connection
/// arriving with no socket listening is reset, and browsers do not retry those loads.
const STATION_QUEUE: usize = 8;
// The setup page opens its page, stylesheet and three scripts at once; with fewer
// listeners the scripts were refused and the page came up without Wi-Fi list or map.
const AP_QUEUE: usize = 4;
/// Buffers for reading, routing and answering one request. A live stream keeps its buffer
/// while open; at most three streams leave at least one buffer for other requests.
const WORKERS: usize = 4;
struct Work {
    bytes: [u8; http::REQUEST_LIMIT],
    out: [u8; http::RESPONSE_LIMIT],
    request: MaybeUninit<Request>,
}
/// Zeroed and uninitialised, so the buffers live in .bss rather than flash.
static mut WORK: [Work; WORKERS] = [const {
    Work {
        bytes: [0; http::REQUEST_LIMIT],
        out: [0; http::RESPONSE_LIMIT],
        request: MaybeUninit::uninit(),
    }
}; WORKERS];
/// Indices of free `WORK` entries; holding one gives exclusive use of that entry.
static FREE: Channel<CriticalSectionRawMutex, usize, WORKERS> = Channel::new();
struct Slot(usize);
impl Drop for Slot {
    fn drop(&mut self) {
        let _ = FREE.try_send(self.0);
    }
}
#[embassy_executor::task(pool_size = STATION_QUEUE + AP_QUEUE)]
async fn http_connection(stack: Stack<'static>, ap: bool) {
    let mut rx = [0u8; 1024];
    let mut tx = [0u8; 1536];
    loop {
        let mut socket = TcpSocket::new(stack, &mut rx, &mut tx);
        // No progress for this long ends the connection. It covers the wait for a work buffer
        // (the client sends nothing meanwhile) and must outlast TCP's retransmission backoff
        // (1, 2, 4, 8 s…) on a lossy link.
        socket.set_timeout(Some(Duration::from_secs(30)));
        if socket.accept(80).await.is_err() {
            Timer::after_millis(100).await;
            continue;
        }
        crate::woke(crate::Task::Http);
        if ap {
            // TCP reached the setup page's server; "Setup HTTP" follows once a request arrives.
            match socket.remote_endpoint() {
                Some(peer) => log::info!("Setup TCP: connection from {peer}"),
                None => log::info!("Setup TCP: connection"),
            }
        }
        LAST_REQUEST_MS.store(crate::now_ms() as u32, Ordering::Relaxed);
        REQUEST.signal(());
        // Take a work buffer only once the request starts arriving: browsers preconnect
        // and may stay silent, which must not tie up a buffer.
        if with_timeout(Duration::from_secs(10), socket.wait_read_ready())
            .await
            .is_err()
        {
            if ap {
                log::info!("Setup TCP: no request within 10 s");
            }
            socket.abort();
            continue;
        }
        let slot = Slot(FREE.receive().await);
        let Work {
            bytes,
            out,
            request,
        } = unsafe { &mut *addr_of_mut!(WORK[slot.0]) };
        // Generous totals: a slow link (weak signal, radio waking from modem sleep) must
        // not cut a transfer short. The socket's 30 s timeout still ends stalled peers.
        let req = with_timeout(
            Duration::from_secs(15),
            http::read_request_into(&mut socket, bytes),
        )
        .await;
        if let Ok(Ok(parsed)) = req {
            let req: &mut Request = request.write(parsed);
            if ap {
                log::info!("Setup HTTP: {} {}", req.method, req.path);
                // The setup network serves the minimal Wi-Fi page: the full one needs more
                // parallel requests than its four connection handlers.
                if req.path == "/" {
                    req.path = "/setup.html".try_into().unwrap();
                }
            }
            let req: &Request = req;
            let counter = if ap { &AP_EVENTS } else { &STA_EVENTS };
            let mut permit = None;
            let mut rejected = false;
            let stream = http::Stream::for_path(&req.path);
            if stream.is_some() {
                if counter
                    .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                        (n < if ap { 1 } else { 2 }).then_some(n + 1)
                    })
                    .is_ok()
                {
                    permit = Some(StreamPermit(counter));
                } else {
                    rejected = true;
                }
            }
            let mut reboot = false;
            let response = if req.method == "GET" && req.path == "/api/wifi/scan" {
                crate::scan::route(out).await
            } else if req.path.starts_with("/api/ota/")
                || req.path == "/api/reboot"
                || req.path == "/api/wifi/forget"
            {
                let result = crate::ota::route(req, out).await;
                reboot = result.1;
                result.0
            } else if rejected {
                http::error("live stream capacity reached", out, 503)
            } else {
                let mut g = APP.lock().await;
                if ap {
                    http::route_ap(g.as_mut().unwrap(), req, false, out)
                } else {
                    http::route(g.as_mut().unwrap(), req, false, out)
                }
            };
            if req.method != "GET" {
                crate::app_changed();
            }
            let events = response.events;
            let started = Instant::now();
            // Each 4 KiB must go within 15 s, so a large file on a slow link keeps going
            // as long as it makes progress.
            let mut written = with_timeout(
                Duration::from_secs(15),
                socket.write_all(http::headers(&response).as_bytes()),
            )
            .await
            .is_ok_and(|r| r.is_ok());
            for chunk in response.body.chunks(4096) {
                written = written
                    && with_timeout(Duration::from_secs(15), socket.write_all(chunk))
                        .await
                        .is_ok_and(|r| r.is_ok());
            }
            let written = written
                && matches!(
                    with_timeout(Duration::from_secs(15), socket.flush()).await,
                    Ok(Ok(()))
                );
            if ap {
                log::info!(
                    "Setup HTTP: {} {} bytes in {} ms",
                    if written { "sent" } else { "FAILED sending" },
                    response.body.len(),
                    (Instant::now() - started).as_millis()
                );
            }
            if written
                && events
                && let Some(stream) = stream
            {
                let mut cursor = http::EventCursor::new(stream);
                let peer = socket.remote_endpoint().map(|endpoint| (ap, endpoint.addr));
                let serial = newest_stream(peer);
                loop {
                    crate::woke(crate::Task::Events);
                    if !is_newest(peer, serial) {
                        break;
                    }
                    let n = cursor.next(APP.lock().await.as_ref().unwrap(), false, out);
                    if let Some(n) = n
                        && !matches!(
                            with_timeout(Duration::from_secs(15), socket.write_all(&out[..n]))
                                .await,
                            Ok(Ok(()))
                        )
                    {
                        break;
                    }
                    Timer::after_millis(200).await;
                }
            }
            drop(permit);
            if reboot {
                socket.close();
                let _ = with_timeout(Duration::from_secs(2), socket.flush()).await;
                Timer::after_millis(500).await;
                esp_hal::system::software_reset();
            }
        } else if let Ok(Err(error)) = req
            && http::malformed_request(error)
        {
            let response = http::error(error, out, 400);
            let _ = with_timeout(
                Duration::from_secs(1),
                http::write_response(&mut socket, &response),
            )
            .await;
        }
        // Free the work buffer before waiting for the close handshake.
        drop(slot);
        socket.close();
        let _ = with_timeout(Duration::from_millis(500), socket.flush()).await;
        socket.abort();
    }
}

#[embassy_executor::task]
async fn sntp(stack: Stack<'static>) {
    let mut rx = [0; 256];
    let mut tx = [0; 128];
    let mut rm = [PacketMetadata::EMPTY; 2];
    let mut tm = [PacketMetadata::EMPTY; 1];
    let mut socket = UdpSocket::new(stack, &mut rm, &mut rx, &mut tm, &mut tx);
    socket.bind(0).unwrap();
    // Next attempt after a failure; the last success, which with the interval setting
    // decides the next sync (changing the interval takes effect at once).
    let mut retry_at = 0;
    let mut synced_at: Option<u64> = None;
    // A sync proved the saved credentials; record it once no other save is pending.
    let mut verify = false;
    let mut logged_verify = false;
    let mut server = heapless::String::<95>::new();
    loop {
        Timer::after_secs(1).await;
        crate::woke(crate::Task::Sntp);
        if verify {
            // Retried each second: another save may be pending (409) when the sync lands.
            let result = APP.lock().await.as_mut().unwrap().wifi_verified();
            match result {
                Ok(queued) => {
                    verify = false;
                    if queued.is_some() {
                        crate::app_changed();
                    }
                }
                Err(e) if !logged_verify => {
                    log::warn!("Wi-Fi: could not record verified credentials yet: {e:?}");
                    logged_verify = true;
                }
                Err(_) => {}
            }
        }
        let (configured, interval) = {
            let g = APP.lock().await;
            let config = &g.as_ref().unwrap().settings.config;
            (config.ntp_server.clone(), config.sync_interval_ms())
        };
        if configured != server {
            server = configured;
            retry_at = 0;
            synced_at = None;
        }
        let due = match (synced_at, interval) {
            (None, _) => retry_at,
            (Some(at), Some(interval)) => (at + interval).max(retry_at),
            (Some(_), None) => u64::MAX,
        };
        if now_ms() < due || !stack.is_config_up() {
            continue;
        }
        let result = with_timeout(Duration::from_secs(10), async {
            let addresses = stack
                .dns_query(&server, DnsQueryType::A)
                .await
                .map_err(|_| ())?;
            let address = *addresses.first().ok_or(())?;
            let mut packet = [0u8; 48];
            packet[0] = 0x23;
            esp_hal::rng::Rng::new().read(&mut packet[40..48]);
            let mut nonce = [0; 8];
            nonce.copy_from_slice(&packet[40..]);
            socket
                .send_to(&packet, IpEndpoint::new(address, 123))
                .await
                .map_err(|_| ())?;
            let (n, metadata) = socket.recv_from(&mut packet).await.map_err(|_| ())?;
            if n < 48
                || metadata.endpoint.addr != address
                || metadata.endpoint.port != 123
                || packet[0] & 7 != 4
                || packet[0] >> 6 == 3
                || !(1..=15).contains(&packet[1])
                || packet[24..32] != nonce
            {
                return Err(());
            }
            let seconds = u32::from_be_bytes(packet[40..44].try_into().unwrap()) as i64;
            // NTP era 1 starts in 2036. Accept UTC years 2000..2100 only.
            let epoch = if seconds < 2_208_988_800 {
                seconds + (1i64 << 32) - 2_208_988_800
            } else {
                seconds - 2_208_988_800
            };
            if !display_core::VALID_EPOCH_SECONDS.contains(&epoch) {
                return Err(());
            }
            let fraction = u32::from_be_bytes(packet[44..48].try_into().unwrap());
            Ok(epoch * 1000 + ((fraction as u64 * 1000) >> 32) as i64)
        })
        .await;
        let now = now_ms();
        if let Ok(Ok(epoch_ms)) = result {
            {
                let mut c = CLOCK.lock().await;
                c.epoch_ms = epoch_ms;
                c.at_ms = now;
                c.last_sync_ms = now;
                c.valid = true;
            }
            {
                let mut g = APP.lock().await;
                let app = g.as_mut().unwrap();
                app.health.last_sync = epoch_ms / 1000;
                app.health.syncs += 1;
                // Time from the internet proves the saved credentials work.
                verify = true;
            }
            crate::app_changed();
            synced_at = Some(now);
        } else {
            retry_at = now + 30000;
        }
    }
}

#[embassy_executor::task]
async fn dhcp(stack: Stack<'static>) {
    let mut rx = [0; 1200];
    let mut tx = [0; 1200];
    let mut rm = [PacketMetadata::EMPTY; 2];
    let mut tm = [PacketMetadata::EMPTY; 2];
    let mut socket = UdpSocket::new(stack, &mut rm, &mut rx, &mut tm, &mut tx);
    socket.bind(67).unwrap();
    let mut leases: [[u8; 6]; 4] = [[0; 6]; 4];
    let mut packet = [0u8; 576];
    loop {
        let Ok((n, _)) = socket.recv_from(&mut packet).await else {
            continue;
        };
        crate::woke(crate::Task::Dhcp);
        if n < 240
            || packet[0] != 1
            || packet[1] != 1
            || packet[2] != 6
            || packet[236..240] != [99, 130, 83, 99]
        {
            continue;
        }
        let mac: [u8; 6] = packet[28..34].try_into().unwrap();
        let mut kind = 0;
        let mut other_server = false;
        let mut p = 240;
        while p < n {
            let tag = packet[p];
            p += 1;
            if tag == 255 {
                break;
            }
            if tag == 0 {
                continue;
            }
            if p >= n {
                break;
            }
            let len = packet[p] as usize;
            p += 1;
            if p + len > n {
                break;
            }
            if tag == 53 && len == 1 {
                kind = packet[p];
            }
            if tag == 54 && len == 4 && packet[p..p + 4] != ADDRESS {
                other_server = true;
            }
            p += len;
        }
        if !matches!(kind, 1 | 3) || other_server {
            continue;
        }
        let slot = leases
            .iter()
            .position(|m| m == &mac)
            .or_else(|| leases.iter().position(|m| m == &[0; 6]));
        let Some(slot) = slot else {
            continue;
        };
        leases[slot] = mac;
        log::info!(
            "Setup DHCP: {} 192.168.4.{} to {}",
            if kind == 1 { "offer" } else { "ack" },
            slot + 2,
            Mac(&mac)
        );
        packet[0] = 2;
        packet[3] = 0;
        packet[8..12].fill(0);
        packet[12..16].fill(0);
        let [a, b, c, _] = ADDRESS;
        packet[16..20].copy_from_slice(&[a, b, c, slot as u8 + 2]);
        packet[20..24].copy_from_slice(&ADDRESS);
        packet[24..28].fill(0);
        packet[34..236].fill(0);
        packet[240..].fill(0);
        let options = captive::dhcp_options(kind == 1);
        packet[240..240 + options.len()].copy_from_slice(&options);
        let _ = socket
            .send_to(
                &packet[..300],
                IpEndpoint::new(Ipv4Address::BROADCAST.into(), 68),
            )
            .await;
    }
}

#[embassy_executor::task]
async fn captive_dns(stack: Stack<'static>) {
    let mut rx = [0; 1024];
    let mut tx = [0; 1024];
    let mut rm = [PacketMetadata::EMPTY; 2];
    let mut tm = [PacketMetadata::EMPTY; 2];
    let mut socket = UdpSocket::new(stack, &mut rm, &mut rx, &mut tm, &mut tx);
    socket.bind(53).unwrap();
    let mut query = [0; captive::DNS_LIMIT];
    let mut response = [0; captive::DNS_LIMIT];
    loop {
        let Ok((n, peer)) = socket.recv_from(&mut query).await else {
            continue;
        };
        crate::woke(crate::Task::Dns);
        // Which names a joining phone looks up shows whether its captive-portal check runs.
        if let Some(name) = captive::dns_name(&query[..n]) {
            log::info!("Setup DNS: {name}");
        }
        if let Some(size) = captive::dns_response(&query[..n], &mut response) {
            let _ = socket.send_to(&response[..size], peer).await;
        }
    }
}
