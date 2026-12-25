//! Resource ceilings of a computer, which runs untrusted page content: one runaway page must not
//! starve the host or other bots.

use rakazo_core::js::{parse_number, safe_integer, trim};
use serde_json::{Map, Value};

type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

/// The daemon refuses a lower memory limit when a container is created.
const MIN_MEMORY_BYTES: u64 = 6 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub memory: u64,
    /// Memory plus swap; -1 is Docker's "no swap cap".
    pub memory_swap: i64,
    pub nano_cpus: u64,
    pub pids: u64,
}

fn unlimited(value: &str) -> bool {
    matches!(
        trim(value).to_lowercase().as_str(),
        "0" | "unlimited" | "none"
    )
}

/// A whole number above zero that JavaScript keeps exactly.
fn positive(value: Option<f64>) -> Option<u64> {
    let value = u64::try_from(safe_integer(value?)?).ok()?;
    (value > 0).then_some(value)
}

/// `2g`, `1536m` or a byte count: the number and what it counts.
fn size(value: &str) -> Option<(f64, f64)> {
    let digits = value
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(value.len());
    let (number, unit) = value.split_at(digits);
    let filled = |part: &str| !part.is_empty() && part.bytes().all(|digit| digit.is_ascii_digit());
    let valid = match number.split_once('.') {
        Some((whole, fraction)) => filled(whole) && filled(fraction),
        None => filled(number),
    };
    let scale = match trim(unit).to_ascii_lowercase().as_str() {
        "" | "b" | "bb" => 1.0,
        "k" | "kb" => 1024.0,
        "m" | "mb" => 1024.0 * 1024.0,
        "g" | "gb" => 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((number.parse().ok().filter(|_| valid)?, scale))
}

fn memory_bytes(name: &str, raw: &str) -> Result<u64, String> {
    if unlimited(raw) {
        return Ok(0);
    }
    let (number, scale) = size(trim(raw)).ok_or_else(|| {
        format!("{name} must be a size like \"2g\", \"1536m\" or a byte count, received \"{raw}\"")
    })?;
    let bytes = positive(Some((number * scale).floor())).ok_or_else(|| {
        format!("{name} must resolve to a positive byte count, received \"{raw}\"")
    })?;
    if bytes < MIN_MEMORY_BYTES {
        return Err(format!(
            "{name} must be at least 6m, Docker's minimum, received \"{raw}\""
        ));
    }
    Ok(bytes)
}

/// Docker's NanoCpus, 1e9 per core.
fn nano_cpus(name: &str, raw: &str) -> Result<u64, String> {
    if unlimited(raw) {
        return Ok(0);
    }
    positive(parse_number(raw).map(|cpus| (cpus * 1e9).floor()))
        .ok_or_else(|| format!("{name} must be a positive number of CPUs, received \"{raw}\""))
}

fn pids(name: &str, raw: &str) -> Result<u64, String> {
    if unlimited(raw) {
        return Ok(0);
    }
    positive(parse_number(raw))
        .ok_or_else(|| format!("{name} must be a positive integer, received \"{raw}\""))
}

impl Limits {
    pub fn from_env(env: Env) -> Result<Self, String> {
        let setting = |name: &str, fallback: &str| {
            env(name)
                .filter(|value| !trim(value).is_empty())
                .unwrap_or_else(|| fallback.to_owned())
        };
        let name = "RAKAZO_COMPUTER_MEMORY";
        let memory = memory_bytes(name, &setting(name, "2g"))?;
        let name = "RAKAZO_COMPUTER_SWAP";
        let raw = setting(name, "0");
        let swap = match trim(&raw).to_lowercase().as_str() {
            "unlimited" => None,
            _ => Some(memory_bytes(name, &raw)?),
        };
        let name = "RAKAZO_COMPUTER_CPUS";
        let nano_cpus = nano_cpus(name, &setting(name, "2"))?;
        let name = "RAKAZO_COMPUTER_PIDS_LIMIT";
        let pids = pids(name, &setting(name, "2048"))?;
        Ok(Self {
            memory,
            // Set together with memory: left out, a container may swap to twice its memory.
            memory_swap: match swap {
                _ if memory == 0 => 0,
                None => -1,
                Some(swap) => i64::try_from(memory + swap).unwrap_or(-1),
            },
            nano_cpus,
            pids,
        })
    }

    pub fn add_to(&self, host: &mut Map<String, Value>) {
        host.insert("Memory".into(), self.memory.into());
        host.insert("MemorySwap".into(), self.memory_swap.into());
        host.insert("NanoCpus".into(), self.nano_cpus.into());
        host.insert("PidsLimit".into(), self.pids.into());
    }
}

/// A count where nothing, 0, `none` and `unlimited` mean no cap.
pub fn count(name: &str, value: Option<&str>) -> Result<Option<u64>, String> {
    let value = value.unwrap_or_default();
    if trim(value).is_empty() || unlimited(value) {
        return Ok(None);
    }
    positive(parse_number(value))
        .map(Some)
        .ok_or_else(|| format!("{name} must be a positive integer, or 0 for no configured cap"))
}

/// `SANDBOX_COMPUTER_COMPUTE_GPUS`: `all` or a count, as Docker's device count, where -1 is all.
pub fn compute_gpus(value: Option<&str>) -> Result<Option<i64>, String> {
    let raw = trim(value.unwrap_or_default());
    match raw {
        "" => Ok(None),
        "all" => Ok(Some(-1)),
        _ => {
            let digits = !raw.starts_with('0') && raw.bytes().all(|digit| digit.is_ascii_digit());
            let count = positive(parse_number(raw)).filter(|_| digits);
            count
                .and_then(|count| i64::try_from(count).ok())
                .map(Some)
                .ok_or_else(|| {
                    format!("Unsupported SANDBOX_COMPUTER_COMPUTE_GPUS: \"{raw}\" (expected all or a positive count)")
                })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits(pairs: &[(&str, &str)]) -> Result<Limits, String> {
        Limits::from_env(&|name| {
            let short = name.strip_prefix("RAKAZO_COMPUTER_")?;
            let found = pairs.iter().find(|(key, _)| *key == short)?;
            Some(found.1.to_owned())
        })
    }

    #[test]
    fn reads_sizes_and_counts() {
        const GIB: u64 = 1 << 30;
        let default = limits(&[("CPUS", " ")]).unwrap();
        assert_eq!(
            default,
            Limits {
                memory: 2 * GIB,
                memory_swap: 2 << 30,
                nano_cpus: 2_000_000_000,
                pids: 2048
            }
        );
        let own = limits(&[
            ("MEMORY", "1.5 GB"),
            ("SWAP", "512m"),
            ("CPUS", "0.5"),
            ("PIDS_LIMIT", "none"),
        ]);
        let own = own.unwrap();
        assert_eq!(own.memory, GIB * 3 / 2);
        assert_eq!(own.memory_swap, 2 << 30);
        assert_eq!((own.nano_cpus, own.pids), (500_000_000, 0));
        assert_eq!(limits(&[("SWAP", "unlimited")]).unwrap().memory_swap, -1);
        assert_eq!(
            limits(&[("MEMORY", "0"), ("SWAP", "1g")])
                .unwrap()
                .memory_swap,
            0
        );
        for refused in [
            ("MEMORY", "2t"),
            ("MEMORY", "1.g"),
            ("MEMORY", "5m"),
            ("MEMORY", "-1"),
            ("CPUS", "0.0000000001"),
            ("CPUS", "two"),
            ("CPUS", "1e300"),
            ("PIDS_LIMIT", "1.5"),
            ("SWAP", "1x"),
        ] {
            assert!(limits(&[refused]).is_err(), "{refused:?}");
        }
        assert_eq!(count("X", Some(" 3 ")), Ok(Some(3)));
        assert_eq!(count("X", Some("0")), Ok(None));
        assert!(count("X", Some("-1")).is_err());
        assert_eq!(compute_gpus(Some("all")), Ok(Some(-1)));
        assert_eq!(compute_gpus(Some("2")), Ok(Some(2)));
        assert!(compute_gpus(Some("02")).is_err());
    }
}
