//! Work the commander has lost track of: a mission handed off that no one
//! picked up, or a mission waiting while its first operator has room. In a
//! busy deployment the commander drops these; Legion points them out, once
//! each, while the commander is idle.

use legion_proto::{MissionId, MissionStatus};

use crate::constants::STALL_GRACE_MS;

pub struct MissionView {
    pub id: MissionId,
    pub status: MissionStatus,
    /// When it was last handed off, if it was.
    pub handed_off_at_ms: Option<i64>,
    /// Whether a session is working on it now.
    pub is_being_worked: bool,
}

#[derive(Debug, PartialEq, Eq, Clone)]
pub enum Stall {
    NotPickedUp { mission: MissionId, since_ms: i64 },
    WaitingWithRoom { mission: MissionId },
}

impl Stall {
    /// What it's remembered by, so each is pointed out only once.
    pub fn key(&self) -> String {
        match self {
            Stall::NotPickedUp { mission, since_ms } => format!("not-picked-up:{}:{since_ms}", mission.as_str()),
            Stall::WaitingWithRoom { mission } => format!("waiting:{}", mission.as_str()),
        }
    }
}

/// Whether a session on a handed-off mission is working it: busy now, or it
/// took a turn since the handoff and paused (a long run in the background).
/// A session that handed the mission on took its last turn before.
pub fn works_on_mission(is_busy: bool, turn_started_ms: Option<i64>, handed_off_at_ms: Option<i64>) -> bool {
    is_busy || turn_started_ms.zip(handed_off_at_ms).is_some_and(|(turn, handoff)| turn >= handoff)
}

/// The stalls in one deployment. `first_has_room`: the pipeline's first
/// operator has a free or idle copy to start on a waiting mission.
pub fn stalls(missions: &[MissionView], first_has_room: bool, now_ms: i64) -> Vec<Stall> {
    missions
        .iter()
        .filter_map(|mission| match (mission.status, mission.handed_off_at_ms) {
            (MissionStatus::HandedOff, Some(since_ms)) if !mission.is_being_worked && now_ms - since_ms >= STALL_GRACE_MS => {
                Some(Stall::NotPickedUp { mission: mission.id.clone(), since_ms })
            }
            (MissionStatus::Waiting, _) if first_has_room => Some(Stall::WaitingWithRoom { mission: mission.id.clone() }),
            _ => None,
        })
        .collect()
}

pub fn stall_reminder(stalls: &[Stall], first_operator: &str) -> String {
    let lines: Vec<String> = stalls
        .iter()
        .map(|stall| match stall {
            Stall::NotPickedUp { mission, .. } => format!("- mission {} was handed off and no one is working on it: start or message whoever is next", mission.tail()),
            Stall::WaitingWithRoom { mission } => format!("- mission {} is waiting and {first_operator} has room: start it", mission.tail()),
        })
        .collect();
    format!("Work waiting on you:\n{}", lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::test_mission_id;

    fn mission(number: u32, status: MissionStatus, handed_off_at_ms: Option<i64>, is_being_worked: bool) -> MissionView {
        MissionView { id: test_mission_id(number), status, handed_off_at_ms, is_being_worked }
    }

    #[test]
    fn a_session_paused_since_the_handoff_still_works_the_mission() {
        assert!(works_on_mission(true, None, Some(100)));
        assert!(works_on_mission(false, Some(150), Some(100)));
        assert!(!works_on_mission(false, Some(50), Some(100)));
        assert!(!works_on_mission(false, None, Some(100)));
    }

    #[test]
    fn a_handoff_no_one_picked_up_stalls_after_the_grace() {
        let missions = [mission(11, MissionStatus::HandedOff, Some(0), false)];
        assert!(stalls(&missions, false, STALL_GRACE_MS - 1).is_empty());
        assert_eq!(stalls(&missions, false, STALL_GRACE_MS), vec![Stall::NotPickedUp { mission: test_mission_id(11), since_ms: 0 }]);
    }

    #[test]
    fn a_handoff_someone_is_working_on_doesnt_stall() {
        let missions = [mission(11, MissionStatus::HandedOff, Some(0), true)];
        assert!(stalls(&missions, false, STALL_GRACE_MS * 2).is_empty());
    }

    #[test]
    fn waiting_missions_stall_only_when_there_is_room() {
        let missions = [mission(15, MissionStatus::Waiting, None, false), mission(16, MissionStatus::Started, None, true)];
        assert!(stalls(&missions, false, 0).is_empty());
        assert_eq!(stalls(&missions, true, 0), vec![Stall::WaitingWithRoom { mission: test_mission_id(15) }]);
    }

    #[test]
    fn each_stall_is_remembered_by_its_mission_and_handoff() {
        assert_ne!(Stall::NotPickedUp { mission: test_mission_id(11), since_ms: 1 }.key(), Stall::NotPickedUp { mission: test_mission_id(11), since_ms: 2 }.key());
        let text = stall_reminder(&[Stall::WaitingWithRoom { mission: test_mission_id(15) }], "planner");
        assert!(text.contains("mission 000015 is waiting and planner has room"));
    }
}
