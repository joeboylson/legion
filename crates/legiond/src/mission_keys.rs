//! Naming a mission the way people and operators do: by its whole ID or
//! enough of its end to pick out one.

use legion_proto::{MissionId, MISSION_TAIL_LENGTH};

/// The one mission among `missions` whose ID ends with `key`, ignoring case.
pub fn mission_for_key(missions: &[MissionId], key: &str, deployment_name: &str) -> Result<MissionId, String> {
    let wanted_ending = key.trim().to_uppercase();
    if wanted_ending.chars().count() < MISSION_TAIL_LENGTH {
        return Err(format!("{key:?} is too short to name a mission: give at least the last {MISSION_TAIL_LENGTH} characters of its ID"));
    }
    let matching: Vec<&MissionId> = missions.iter().filter(|mission| mission.as_str().ends_with(&wanted_ending)).collect();
    match matching.as_slice() {
        [mission] => Ok((*mission).clone()),
        [] => Err(format!("no mission {key} in deployment {deployment_name}")),
        several => {
            let listed = several.iter().map(|mission| mission.as_str()).collect::<Vec<_>>().join(", ");
            Err(format!("{key} matches missions {listed}; give more characters"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn missions() -> Vec<MissionId> {
        ["01JA2B3C4D5E6F7G8H9JBNCD7Q", "01JA2B3C4D5E6F7G8H9JXNCD7Q", "01JA2B3C4D5E6F7G8H9J000001"].map(|id| MissionId::new(id.into())).to_vec()
    }

    #[test]
    fn a_whole_id_or_a_long_enough_ending_names_its_mission_in_any_case() {
        let missions = missions();
        assert_eq!(mission_for_key(&missions, "01JA2B3C4D5E6F7G8H9JBNCD7Q", "main").unwrap(), missions[0]);
        assert_eq!(mission_for_key(&missions, "jbncd7q", "main").unwrap(), missions[0]);
        assert_eq!(mission_for_key(&missions, " 000001 ", "main").unwrap(), missions[2]);
    }

    #[test]
    fn an_ending_shared_by_several_missions_asks_for_more() {
        let sharing_an_ending = [missions()[0].clone(), MissionId::new("01JA2B3C4D5E6F7G8H9KBNCD7Q".into())];
        let several = mission_for_key(&sharing_an_ending, "bncd7q", "main").unwrap_err();
        assert_eq!(several, "bncd7q matches missions 01JA2B3C4D5E6F7G8H9JBNCD7Q, 01JA2B3C4D5E6F7G8H9KBNCD7Q; give more characters");
        assert_eq!(mission_for_key(&sharing_an_ending, "jbncd7q", "main").unwrap(), sharing_an_ending[0]);
    }

    #[test]
    fn no_match_names_the_deployment() {
        assert_eq!(mission_for_key(&missions(), "ZZZZZZ", "main").unwrap_err(), "no mission ZZZZZZ in deployment main");
    }

    #[test]
    fn too_short_a_key_is_refused_even_when_it_would_match() {
        assert!(mission_for_key(&missions(), "CD7Q", "main").unwrap_err().contains("too short"));
        assert!(mission_for_key(&missions(), "", "main").unwrap_err().contains("too short"));
    }
}
