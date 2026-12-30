//! Timeline tracks of values that are not interpolated (`AttributeType.ofNotInterpolated`).

use serde_json::Value;
use soulshale_data::names::environment_attribute as attribute;

use super::{Easing, Keyframes, map_entry};

/// Which keyframe of a track applies: the earlier one until its ease reaches the next
/// (`LerpFunction.ofStep(1)`).
#[derive(Clone, Debug)]
pub(super) struct Steps {
    keyframes: Keyframes<usize>,
    /// Index of the timeline's clock.
    clock: usize,
}

impl Steps {
    /// The steps of `track` and the values of its keyframes.
    pub(super) fn parse(
        track: &Value,
        period: Option<i32>,
        clock: usize,
    ) -> Option<(Steps, Vec<&Value>)> {
        let (mut ticks, mut values) = (Vec::new(), Vec::new());
        for (index, keyframe) in track.get("keyframes")?.as_array()?.iter().enumerate() {
            let at = i32::try_from(keyframe.get("ticks")?.as_i64()?).ok()?;
            ticks.push((at, index));
            values.push(keyframe.get("value")?);
        }
        let keyframes = Keyframes::bake(Easing::of_track(track)?, &ticks, period)?;
        Some((Steps { keyframes, clock }, values))
    }

    /// The index of the keyframe at the clocks' total ticks.
    pub(super) fn at(&self, clock_ticks: &dyn Fn(usize) -> i64) -> usize {
        self.keyframes
            .sample(clock_ticks(self.clock), |eased, from, to| {
                if eased >= 1.0 { to } else { from }
            })
            .unwrap_or(0)
    }
}

/// A timeline's track of `gameplay/natural_mob_spawns`, its values as in the data pack.
#[derive(Clone, Debug)]
pub struct SpawnTrack {
    /// `modifier`: `overlay`, else the values replace what is below.
    pub overlay: bool,
    pub values: Box<[Value]>,
    steps: Steps,
}

impl SpawnTrack {
    pub(super) fn of_timeline(
        timeline: &Value,
        period: Option<i32>,
        clock: usize,
    ) -> Option<SpawnTrack> {
        let track = map_entry(
            timeline.get("tracks"),
            attribute::GAMEPLAY_NATURAL_MOB_SPAWNS,
        )?;
        let (steps, values) = Steps::parse(track, period, clock)?;
        Some(SpawnTrack {
            overlay: track.get("modifier").and_then(Value::as_str) == Some("overlay"),
            values: values.into_iter().cloned().collect(),
            steps,
        })
    }

    /// The index of the value that applies at the clocks' total ticks.
    pub fn at(&self, clock_ticks: &dyn Fn(usize) -> i64) -> usize {
        self.steps.at(clock_ticks)
    }
}
