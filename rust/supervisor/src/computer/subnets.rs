//! Subnets for computer networks once Docker's own address pools have run out: a /26 each, room
//! for the computer and its screen peers.

use std::net::Ipv4Addr;

use rakazo_core::js::trim;

const DEFAULT_SUBNETS: &str = "10.213.0.0/16";
const PREFIX: u32 = 26;
const SIZE: u64 = 1 << (32 - PREFIX);

/// First and last address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    start: u64,
    end: u64,
}

fn parse(cidr: &str) -> Option<Range> {
    let (address, prefix) = cidr.split_once('/')?;
    let digits = (1..=2).contains(&prefix.len()) && prefix.bytes().all(|b| b.is_ascii_digit());
    let prefix: u32 = prefix
        .parse()
        .ok()
        .filter(|length| digits && *length <= 32)?;
    let address = u64::from(u32::from(address.parse::<Ipv4Addr>().ok()?));
    let size = 1_u64 << (32 - prefix);
    let start = address / size * size;
    Some(Range {
        start,
        end: start + size - 1,
    })
}

impl Range {
    /// `SANDBOX_COMPUTER_SUBNETS`.
    pub fn from_setting(value: Option<&str>) -> Result<Self, String> {
        let cidr = match trim(value.unwrap_or_default()) {
            "" => DEFAULT_SUBNETS,
            cidr => cidr,
        };
        parse(cidr)
            .filter(|range| range.end - range.start + 1 >= SIZE)
            .ok_or_else(|| {
                format!("Unsupported SANDBOX_COMPUTER_SUBNETS: {cidr}. Use an IPv4 range of /{PREFIX} or larger")
            })
    }

    /// The first /26 that overlaps no subnet in use.
    pub fn free_subnet<'s>(&self, used: impl Iterator<Item = &'s str>) -> Option<String> {
        let mut used: Vec<Range> = used.filter_map(parse).collect();
        used.sort_by_key(|taken| taken.start);
        let mut start = self.start;
        for taken in used {
            if start + SIZE - 1 < taken.start {
                break;
            }
            if taken.end >= start {
                start = (taken.end / SIZE + 1) * SIZE;
            }
        }
        if start + SIZE - 1 > self.end {
            return None;
        }
        let address = Ipv4Addr::from(u32::try_from(start).ok()?);
        Some(format!("{address}/{PREFIX}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_first_gap() {
        let range = Range::from_setting(Some(" 10.0.0.77/24 ")).unwrap();
        let free = |used: &[&str]| range.free_subnet(used.iter().copied());
        assert_eq!(free(&[]).as_deref(), Some("10.0.0.0/26"));
        assert_eq!(
            free(&["10.0.0.70/30", "fd00::/64", "10.0.0.0/26"]).as_deref(),
            Some("10.0.0.128/26")
        );
        assert_eq!(free(&["10.0.0.0/8"]), None);
        assert_eq!(free(&["0.0.0.0/0"]), None);
        let last = Range::from_setting(Some("255.255.255.192/26")).unwrap();
        assert_eq!(last.free_subnet(["255.255.255.255/32"].into_iter()), None);
        for refused in [
            "10.0.0.0/27",
            "10.0.0/16",
            "10.0.0.0/33",
            "10.0.0.0",
            "10.0.0.0/+1",
        ] {
            assert!(Range::from_setting(Some(refused)).is_err(), "{refused}");
        }
        assert_eq!(Range::from_setting(Some(" ")), Range::from_setting(None));
    }
}
