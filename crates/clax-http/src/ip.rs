//! Which IP addresses an outbound fetch may reach, on every target: the
//! `net` capability's fetch ([`crate::net`], native) and AT Protocol
//! sign-in's resolver ([`crate::atproto`], native and the Worker).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Whether `ip` is a public unicast address a fetch may connect to: not
/// unspecified, loopback, private, shared (CGNAT), link-local, multicast,
/// broadcast, documentation, benchmarking or reserved. An IPv6 address that
/// embeds an IPv4 one (mapped, or the NAT64 prefix `64:ff9b::/96`) is judged
/// by that IPv4 address; other transition and special IPv6 ranges are refused.
#[must_use]
pub fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => public_v4(v4),
        IpAddr::V6(v6) => public_v6(v6),
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0                                  // "this network", unspecified
        || a == 10                            // private
        || a == 127                           // loopback
        || (a == 100 && (64..128).contains(&b)) // shared address space (CGNAT)
        || (a == 169 && b == 254)             // link-local
        || (a == 172 && (16..32).contains(&b)) // private
        || (a == 192 && b == 0 && c == 0)     // IETF protocol assignments
        || (a == 192 && b == 0 && c == 2)     // documentation
        || (a == 192 && b == 88 && c == 99)   // 6to4 relay anycast
        || (a == 192 && b == 168)             // private
        || (a == 198 && (b == 18 || b == 19)) // benchmarking
        || (a == 198 && b == 51 && c == 100)  // documentation
        || (a == 203 && b == 0 && c == 113)   // documentation
        || a >= 224) // multicast, reserved, broadcast
}

fn public_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return public_v4(v4);
    }
    let s = ip.segments();
    if s[0] == 0x64 && s[1] == 0xff9b && s[2..6] == [0, 0, 0, 0] {
        let [a, b] = s[6].to_be_bytes();
        let [c, d] = s[7].to_be_bytes();
        return public_v4(Ipv4Addr::new(a, b, c, d));
    }
    // Global unicast is 2000::/3; everything outside it (unspecified,
    // loopback, IPv4-compatible, unique-local fc00::/7, link-local
    // fe80::/10, site-local, multicast ff00::/8, discard 100::/64, the
    // NAT64 local-use 64:ff9b:1::/48) is refused.
    if s[0] & 0xe000 != 0x2000 {
        return false;
    }
    // Teredo 2001::/32 and IETF 2001::/23; documentation 2001:db8::/32,
    // 3fff::/20; 6to4 2002::/16.
    let special = (s[0] == 0x2001 && (s[1] < 0x200 || s[1] == 0xdb8))
        || s[0] == 0x2002
        || (s[0] == 0x3fff && s[1] < 0x1000);
    !special
}
