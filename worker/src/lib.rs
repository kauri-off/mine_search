#[cfg(feature = "local-probe")]
pub mod advanced;
pub mod exclusions;
#[cfg(feature = "local-probe")]
mod packets;

use std::net::Ipv4Addr;

use rand::RngExt;
use rand_chacha::ChaCha8Rng;

pub fn generate_random_ip(rng: &mut ChaCha8Rng) -> Ipv4Addr {
    loop {
        let raw_ip: u32 = rng.random();
        let ip = Ipv4Addr::from(raw_ip);
        let octets = ip.octets();

        if octets[0] == 0 || octets[0] > 223 {
            continue;
        }

        if !is_reserved_ip(octets) {
            return ip;
        }
    }
}

// See docs/adr/0007-worker-target-admission.md
pub fn is_probeable_ip(ip: &str) -> bool {
    let Ok(addr) = ip.parse::<Ipv4Addr>() else {
        return false;
    };
    let octets = addr.octets();
    if octets[0] == 0 || octets[0] > 223 {
        return false;
    }
    !is_reserved_ip(octets)
}

pub fn valid_port(port: i32) -> Option<u16> {
    u16::try_from(port).ok().filter(|p| *p != 0)
}

#[inline(always)]
fn is_reserved_ip(octets: [u8; 4]) -> bool {
    match octets[0] {
        10 => true,
        127 => true,
        172 => octets[1] >= 16 && octets[1] <= 31,
        192 => {
            octets[1] == 168
                || (octets[1] == 0 && octets[2] <= 2 && octets[2] != 1)
                || (octets[1] == 88 && octets[2] == 99)
        }
        169 => octets[1] == 254,
        100 => octets[1] >= 64 && octets[1] <= 127,
        198 => (octets[1] == 18 || octets[1] == 19) || (octets[1] == 51 && octets[2] == 100),
        203 => octets[1] == 0 && octets[2] == 113,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_special_purpose_ranges() {
        for ip in [
            "0.1.2.3",
            "10.0.0.1",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.1.1",
            "172.16.0.1",
            "192.0.0.8",
            "192.0.2.1",
            "192.88.99.1",
            "192.168.1.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "255.255.255.255",
        ] {
            assert!(!is_probeable_ip(ip), "{ip} must not be probeable");
        }
    }

    #[test]
    fn accepts_public_and_rejects_non_ipv4() {
        assert!(is_probeable_ip("8.8.8.8"));
        assert!(is_probeable_ip("192.0.1.1"));
        for bad in ["", "example.com", "::1", "1.2.3", "1.2.3.4:25565"] {
            assert!(!is_probeable_ip(bad), "{bad:?} must be rejected");
        }
    }

    #[test]
    fn port_range_is_enforced() {
        assert_eq!(valid_port(25565), Some(25565));
        assert_eq!(valid_port(65535), Some(65535));
        for bad in [0, -1, 65536, 90_001, i32::MIN] {
            assert_eq!(valid_port(bad), None);
        }
    }
}
