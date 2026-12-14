use std::collections::HashMap;

use bevy::prelude::*;
use spine_runtime::AnimationStateData;

/// Crossfade data to apply to [`spine_runtime::AnimationStateData`]. Allows automated crossfading
/// between animations.
///
/// Add this alongside [`crate::SkeletonDataHandle`] when spawning a Spine entity:
///
/// ```
/// # use bevy::prelude::*;
/// # use spine_bevy::prelude::*;
/// # fn doc(mut commands: Commands) {
/// let mut crossfades = Crossfades::new();
///
/// // Blend between walk -> run for 0.2 secs
/// crossfades.add("walk", "run", 0.2);
///
/// // Apply in the other direction too
/// crossfades.add("run", "walk", 0.2);
///
/// commands.spawn((
///     SkeletonDataHandle::default(),
///     crossfades,
/// ));
/// # }
/// ```

#[derive(Component, Default, Debug, Clone, Reflect)]
#[reflect(Component, Default, Debug, Clone)]
pub struct Crossfades {
    mix_durations: HashMap<(String, String), f32>,
}

impl Crossfades {
    pub fn new() -> Self {
        Self {
            mix_durations: HashMap::new(),
        }
    }

    pub fn add(&mut self, from: &str, to: &str, mix_duration: f32) {
        self.mix_durations
            .insert((from.to_owned(), to.to_owned()), mix_duration);
    }

    pub(crate) fn apply(&self, animation_state_data: &mut AnimationStateData) {
        for ((from, to), mix_duration) in self.mix_durations.iter() {
            if let Err(error) = animation_state_data.set_mix_by_name(from, to, *mix_duration) {
                bevy::log::error!(%error, "invalid Spine crossfade");
            }
        }
    }
}
