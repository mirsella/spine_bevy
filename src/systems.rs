//! The plugin's systems, their [`SpineSet`]s, and the event messages.
//! [`SpinePlugin`](crate::SpinePlugin) schedules all of them; they are
//! public for apps that order their own systems against them.

use std::sync::Arc;

use bevy::prelude::*;

pub use crate::native::{SpineKeyframeEvent, SpineStateEvent, drain_spine_events};
use spine_runtime::AnimationStateData;

use crate::{
    asset::SpineSkeletonAsset,
    components::{SpineRender2d, SpineRender3d, SpineSkeleton, SpineSkeletonState},
};

/// The plugin's system sets, chained in this order in `Update`.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SpineSet {
    /// Inserts [`SpineRender2d`] on skeletons with no render-mode marker.
    EnsureMarkers,
    /// Builds [`SpineSkeletonState`] once the asset has loaded.
    Init,
    /// Advances and applies animations, updates world transforms, renders.
    Tick,
    /// Writes the frame's render commands into meshes and materials.
    BuildMeshes,
    /// Forwards events as [`SpineStateEvent`] and [`SpineKeyframeEvent`]
    /// messages.
    Events,
}

/// Inserted by [`initialize_spine_skeletons`] once a skeleton's runtime state
/// exists.
#[derive(Component, Debug, Clone, Copy)]
pub struct SpineInitialized;

/// Builds the [`spine_runtime::Skeleton`] and [`spine_runtime::AnimationState`] for each uninitialized
/// [`SpineSkeleton`] whose asset has loaded, applies the pending animation
/// and skin (logging failures), and inserts [`SpineInitialized`].
pub fn initialize_spine_skeletons(
    mut commands: Commands,
    mut query: Query<(Entity, &mut SpineSkeleton), Without<SpineInitialized>>,
    assets: Res<Assets<SpineSkeletonAsset>>,
) {
    for (entity, mut sk) in &mut query {
        let Some(asset) = assets.get(&sk.asset) else {
            continue;
        };

        let state_data = Arc::new(AnimationStateData::new(Arc::clone(&asset.data)));
        let mut state = SpineSkeletonState::new(state_data);

        if let Some(pending) = sk.pending_animation.take()
            && let Err(err) = state.animation_state.set_animation_by_name(
                pending.track,
                &pending.name,
                pending.looping,
            )
        {
            warn!(
                "spine_bevy: pending animation {:?} on track {} failed: {err:?}",
                pending.name, pending.track
            );
        }

        if let Some(skin) = sk.pending_skin.take() {
            if let Err(err) = state.skeleton.set_skin_by_name(&skin) {
                warn!("spine_bevy: pending skin {skin:?} failed: {err:?}");
            } else {
                state.skeleton.setup_pose_slots();
            }
        }

        sk.state = Some(state);
        commands.entity(entity).insert(SpineInitialized);
    }
}

/// Inserts [`SpineRender2d`] on every [`SpineSkeleton`] that has neither
/// render-mode marker, making 2D the default.
#[allow(clippy::type_complexity)]
pub fn ensure_spine_render_marker(
    mut commands: Commands,
    query: Query<
        Entity,
        (
            With<SpineSkeleton>,
            Without<SpineRender2d>,
            Without<SpineRender3d>,
        ),
    >,
) {
    for entity in &query {
        commands.entity(entity).insert(SpineRender2d);
    }
}

/// Advances each unpaused, initialized skeleton by `delta_secs * time_scale`:
/// updates and applies its [`spine_runtime::AnimationState`], collects keyframe events,
/// updates world transforms with the component's [`spine_runtime::Physics`] mode, and
/// renders into its [`spine_runtime::render::SkeletonRenderer`]. Runs in parallel over skeletons.
#[allow(clippy::type_complexity)]
pub fn tick_spine_skeletons(
    time: Res<Time>,
    mut query: Query<
        (
            Entity,
            &mut SpineSkeleton,
            &crate::SpinePoseCache,
            Ref<Visibility>,
            Has<SpineRender3d>,
        ),
        With<SpineInitialized>,
    >,
    culling: crate::pose::Culling,
) {
    let base_dt = time.delta_secs();
    query
        .par_iter_mut()
        .for_each(|(entity, mut sk, cache, visible, is_3d)| {
            if sk.paused {
                return;
            }
            let dt = base_dt * sk.time_scale;
            let idle = sk.time_scale == 0.0 || *visible == Visibility::Hidden;
            let physics = sk.physics;
            let edited = sk.is_changed() || visible.is_changed();
            let Some(state) = sk.bypass_change_detection().state.as_mut() else {
                return;
            };
            let drawn = if is_3d {
                !state.materials_3d.is_empty()
            } else {
                !state.materials.is_empty()
            };
            if !edited
                && drawn
                && cache.can_reuse(state, idle, entity, &culling, || Some(&state.children))
            {
                state.advance_events(dt);
                return;
            }
            state.update(dt, physics);
            state.renderer.render(&state.skeleton);
            sk.set_changed();
        });
}
