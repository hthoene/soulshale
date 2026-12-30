//! The activities of mob brains and the villager schedules that environment attributes name.

/// `Activity`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Activity {
    Core,
    Idle,
    Work,
    Play,
    Rest,
    Meet,
    Panic,
    Raid,
    PreRaid,
    Hide,
    Fight,
    Celebrate,
    AdmireItem,
    Avoid,
    Ride,
    PlayDead,
    LongJump,
    Ram,
    Tongue,
    Swim,
    LaySpawn,
    Sniff,
    Investigate,
    Roar,
    Emerge,
    Dig,
}

/// A brain's schedule (`Brain.setSchedule`): the attribute that names its activity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Schedule {
    /// `EnvironmentAttributes.VILLAGER_ACTIVITY`.
    Villager,
    /// `EnvironmentAttributes.BABY_VILLAGER_ACTIVITY`.
    BabyVillager,
}

/// The activities the schedules give now, where no biome changes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScheduledActivities {
    pub villager: Activity,
    pub baby_villager: Activity,
}

/// All activities by discriminant.
pub const ACTIVITIES: [Activity; 26] = [
    Activity::Core,
    Activity::Idle,
    Activity::Work,
    Activity::Play,
    Activity::Rest,
    Activity::Meet,
    Activity::Panic,
    Activity::Raid,
    Activity::PreRaid,
    Activity::Hide,
    Activity::Fight,
    Activity::Celebrate,
    Activity::AdmireItem,
    Activity::Avoid,
    Activity::Ride,
    Activity::PlayDead,
    Activity::LongJump,
    Activity::Ram,
    Activity::Tongue,
    Activity::Swim,
    Activity::LaySpawn,
    Activity::Sniff,
    Activity::Investigate,
    Activity::Roar,
    Activity::Emerge,
    Activity::Dig,
];

impl Activity {
    /// Vanilla's name of the activity (its registry key and `hashCode`).
    pub(crate) fn name(self) -> &'static str {
        match self {
            Activity::Core => "core",
            Activity::Idle => "idle",
            Activity::Work => "work",
            Activity::Play => "play",
            Activity::Rest => "rest",
            Activity::Meet => "meet",
            Activity::Panic => "panic",
            Activity::Raid => "raid",
            Activity::PreRaid => "pre_raid",
            Activity::Hide => "hide",
            Activity::Fight => "fight",
            Activity::Celebrate => "celebrate",
            Activity::AdmireItem => "admire_item",
            Activity::Avoid => "avoid",
            Activity::Ride => "ride",
            Activity::PlayDead => "play_dead",
            Activity::LongJump => "long_jump",
            Activity::Ram => "ram",
            Activity::Tongue => "tongue",
            Activity::Swim => "swim",
            Activity::LaySpawn => "lay_spawn",
            Activity::Sniff => "sniff",
            Activity::Investigate => "investigate",
            Activity::Roar => "roar",
            Activity::Emerge => "emerge",
            Activity::Dig => "dig",
        }
    }

    /// The activity with the registry key `name`.
    pub(crate) fn by_name(name: &str) -> Option<Activity> {
        let name = name.strip_prefix("minecraft:").unwrap_or(name);
        ACTIVITIES.into_iter().find(|a| a.name() == name)
    }
}

impl ScheduledActivities {
    /// The activities of Vanilla's `villager_schedule` timeline at a time of the day: the last
    /// keyframe at or before it (the last of the day before the first).
    pub fn vanilla(day_time: i64) -> ScheduledActivities {
        let (villager, baby_villager) = match day_time.rem_euclid(24000) {
            10..2000 => (Activity::Idle, Activity::Idle),
            2000..3000 => (Activity::Work, Activity::Idle),
            3000..6000 => (Activity::Work, Activity::Play),
            6000..9000 => (Activity::Work, Activity::Idle),
            9000..10000 => (Activity::Meet, Activity::Idle),
            10000..11000 => (Activity::Meet, Activity::Play),
            11000..12000 => (Activity::Idle, Activity::Play),
            _ => (Activity::Rest, Activity::Rest),
        };
        ScheduledActivities {
            villager,
            baby_villager,
        }
    }

    /// The activity of `schedule`.
    pub fn of(self, schedule: Schedule) -> Activity {
        match schedule {
            Schedule::Villager => self.villager,
            Schedule::BabyVillager => self.baby_villager,
        }
    }
}

impl Default for ScheduledActivities {
    fn default() -> Self {
        ScheduledActivities::vanilla(0)
    }
}
