//! Short IDs for deployments and sessions, ULIDs for missions, and a stable
//! hash for folder paths.

use std::sync::{
    atomic::{AtomicU64, Ordering},
    LazyLock, Mutex,
};

use legion_proto::MissionId;
use ulid::Generator;

const FNV_OFFSET_BASIS: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;

/// FNV-1a: stable across Rust releases, unlike the standard library's hasher,
/// so a folder keeps the same outside folder name.
pub fn stable_hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(FNV_OFFSET_BASIS, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(FNV_PRIME))
}

pub fn short_hash(bytes: &[u8]) -> String {
    format!("{:08x}", stable_hash(bytes) as u32)
}

/// Unique within this machine: the time, a counter and the process.
pub fn new_id() -> String {
    static ISSUED_COUNT: AtomicU64 = AtomicU64::new(0);
    let issued_number = ISSUED_COUNT.fetch_add(1, Ordering::Relaxed);
    let nanos_since_epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    short_hash(format!("{nanos_since_epoch}-{issued_number}-{}", std::process::id()).as_bytes())
}

/// One generator for the whole of legiond, so two missions made in the same
/// millisecond still sort in the order they were made.
static MISSION_ID_GENERATOR: LazyLock<Mutex<Generator>> = LazyLock::new(|| Mutex::new(Generator::new()));

pub fn new_mission_id() -> Result<MissionId, String> {
    let ulid = MISSION_ID_GENERATOR.lock().unwrap().generate().map_err(|error| format!("can't make a mission ID: {error}"))?;
    Ok(MissionId::new(ulid.to_string()))
}

/// A made-up mission ID for tests, the same each time for the same number.
#[cfg(test)]
pub fn test_mission_id(number: u32) -> MissionId {
    MissionId::new(format!("01JA2B3C4D5E6F7G8H9J{number:06}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mission_ids_are_ulids_that_sort_in_the_order_they_were_made() {
        let made: Vec<MissionId> = (0..50).map(|_| new_mission_id().unwrap()).collect();
        let mut sorted = made.clone();
        sorted.sort();
        assert_eq!(made, sorted);
        assert!(made.iter().all(|mission| ulid::Ulid::from_string(mission.as_str()).is_ok()));
    }

    #[test]
    fn hash_is_stable() {
        assert_eq!(stable_hash(b""), FNV_OFFSET_BASIS);
        assert_eq!(short_hash(b"/repo"), short_hash(b"/repo"));
        assert_ne!(short_hash(b"/repo"), short_hash(b"/repo2"));
    }

    #[test]
    fn short_hash_is_eight_hex_digits() {
        let hash = short_hash(b"anything");
        assert_eq!(hash.len(), 8);
        assert!(hash.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn ids_differ() {
        assert_ne!(new_id(), new_id());
    }
}
