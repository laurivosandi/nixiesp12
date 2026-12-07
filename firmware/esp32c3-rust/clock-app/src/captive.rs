//! Setup-network DHCP options and bounded wildcard DNS (IPv4 only).
pub const ADDRESS: [u8; 4] = [192, 168, 4, 1];
/// Literal form of [`ADDRESS`], usable inside `concat!`.
#[macro_export]
macro_rules! setup_url {
    () => {
        "http://192.168.4.1/"
    };
}
pub const URL: &str = setup_url!();
pub const DNS_LIMIT: usize = 512;
pub const AP_PASSWORD: &str = "nixieclock";
const LEASE_SECONDS: u32 = 3600;

/// DHCP OFFER/ACK options: server, lease, /24 mask, and the setup address as router and DNS.
pub fn dhcp_options(offer: bool) -> [u8; 34] {
    let [a, b, c, d] = ADDRESS;
    let [l0, l1, l2, l3] = LEASE_SECONDS.to_be_bytes();
    #[rustfmt::skip]
    let options = [
        53, 1, if offer { 2 } else { 5 },
        54, 4, a, b, c, d,
        51, 4, l0, l1, l2, l3,
        1, 4, 255, 255, 255, 0,
        3, 4, a, b, c, d,
        6, 4, a, b, c, d,
        255,
    ];
    options
}

/// The name asked for in a DNS query, dotted, for logging; `None` if malformed or too long.
pub fn dns_name(query: &[u8]) -> Option<heapless::String<96>> {
    let mut name = heapless::String::new();
    let mut at = 12;
    loop {
        let length = *query.get(at)? as usize;
        if length == 0 {
            return Some(name);
        }
        if length > 63 {
            return None;
        }
        let label = query.get(at + 1..at + 1 + length)?;
        if !name.is_empty() {
            name.push('.').ok()?;
        }
        for &b in label {
            name.push(if b.is_ascii_graphic() { b as char } else { '?' })
                .ok()?;
        }
        at += 1 + length;
    }
}
/// Resolve all IN/A names to the setup page. IPv6 and other types get NODATA,
/// so dual-stack clients continue with A instead of waiting for an IPv6 timeout.
/// Ignore responses, malformed names, compressed questions and nonstandard opcodes.
pub fn dns_response(query: &[u8], out: &mut [u8]) -> Option<usize> {
    if !(17..=DNS_LIMIT).contains(&query.len())
        || query[2] & 0xf8 != 0
        || query[4..6] != [0, 1]
        || query[6..10] != [0; 4]
    {
        return None;
    }
    let mut end = 12;
    loop {
        let length = *query.get(end)? as usize;
        if length > 63 {
            return None;
        }
        end += 1;
        if length == 0 {
            break;
        }
        end = end.checked_add(length)?;
        if end > query.len() || end - 12 >= 255 {
            return None;
        }
    }
    if end - 12 > 255 {
        return None;
    }
    let qtype = u16::from_be_bytes(query.get(end..end + 2)?.try_into().ok()?);
    let class = u16::from_be_bytes(query.get(end + 2..end + 4)?.try_into().ok()?);
    end += 4;
    let answer = qtype == 1 && class == 1;
    let length = end + if answer { 16 } else { 0 };
    if out.len() < length {
        return None;
    }
    out[..end].copy_from_slice(&query[..end]);
    out[2] = 0x80 | (query[2] & 1); // Response; preserve Recursion Desired.
    out[3] = 0x80; // Recursion Available; NOERROR, no DNSSEC assertion.
    out[6..12].fill(0); // Drop query's EDNS/additional data.
    if answer {
        out[7] = 1;
        // Compressed question name, A/IN, TTL zero, four-byte address.
        out[end..length - 4].copy_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 0, 0, 4]);
        out[length - 4..length].copy_from_slice(&ADDRESS);
    }
    Some(length)
}

#[cfg(test)]
mod tests {
    use super::*;
    const QUERY: &[u8] = b"\x12\x34\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00\x11connectivitycheck\x07gstatic\x03com\x00\x00\x01\x00\x01";
    #[test]
    fn dns_names_are_read_for_the_log() {
        extern crate std;
        let mut q = std::vec![0x12, 0x34, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        for label in ["connectivitycheck", "gstatic", "com"] {
            q.push(label.len() as u8);
            q.extend_from_slice(label.as_bytes());
        }
        q.extend_from_slice(&[0, 0, 1, 0, 1]);
        assert_eq!(dns_name(&q).unwrap(), "connectivitycheck.gstatic.com");
        assert_eq!(dns_name(&q[..20]), None);
    }
    #[test]
    fn ipv4_answer_and_ipv6_nodata() {
        let mut out = [0; DNS_LIMIT];
        let n = dns_response(QUERY, &mut out).unwrap();
        assert_eq!(
            &out[..12],
            b"\x12\x34\x81\x80\x00\x01\x00\x01\x00\x00\x00\x00"
        );
        assert_eq!(&out[n - 4..n], &ADDRESS);
        assert_eq!(&out[12..QUERY.len()], &QUERY[12..]);
        let mut query = heapless::Vec::<u8, DNS_LIMIT>::from_slice(QUERY).unwrap();
        let kind = query.len() - 3;
        query[kind] = 28;
        let n = dns_response(&query, &mut out).unwrap();
        assert_eq!(n, QUERY.len());
        assert_eq!(out[7], 0);
        assert_eq!(out[3] & 15, 0);
        // EDNS options are not reflected into the response.
        query[11] = 1;
        query
            .extend_from_slice(&[0, 0, 41, 4, 208, 0, 0, 0, 0, 0, 0])
            .unwrap();
        assert_eq!(dns_response(&query, &mut out), Some(QUERY.len()));
        assert_eq!(out[11], 0);
    }
    #[test]
    fn malformed_dns_does_not_panic_or_reflect() {
        let mut out = [0; DNS_LIMIT];
        for n in 0..QUERY.len() {
            assert!(dns_response(&QUERY[..n], &mut out).is_none());
        }
        let mut query = heapless::Vec::<u8, DNS_LIMIT>::from_slice(QUERY).unwrap();
        query[12] = 0xc0;
        assert!(dns_response(&query, &mut out).is_none());
        query[12] = 64;
        assert!(dns_response(&query, &mut out).is_none());
        query[12] = 17;
        query[2] = 0x81;
        assert!(dns_response(&query, &mut out).is_none());
        assert!(dns_response(QUERY, &mut [0; 12]).is_none());
    }
    #[test]
    fn url_matches_address() {
        extern crate std;
        let [a, b, c, d] = ADDRESS;
        assert_eq!(URL, std::format!("http://{a}.{b}.{c}.{d}/"));
    }
    #[test]
    fn offers_and_acks_advertise_dns_and_gateway() {
        for offer in [true, false] {
            let options = dhcp_options(offer);
            let mut at = 0;
            let mut dns = false;
            let mut router = false;
            while options[at] != 255 {
                let tag = options[at];
                let size = options[at + 1] as usize;
                if tag == 6 {
                    assert_eq!(&options[at + 2..at + 2 + size], &ADDRESS);
                    dns = true;
                }
                if tag == 3 {
                    assert_eq!(&options[at + 2..at + 2 + size], &ADDRESS);
                    router = true;
                }
                at += 2 + size;
            }
            assert!(dns && router);
            assert_eq!(options[2], if offer { 2 } else { 5 });
        }
    }
}
