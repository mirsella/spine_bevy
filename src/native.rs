//! Parallel advancement is separate from mesh preparation: the game reconciles
//! authoritative playback and edits bone poses between the two systems.
#[cfg(feature = "game")]
use crate::Spine;
use bevy::prelude::*;
use spine_runtime::{
    AnimationState, AnimationStateData, Physics, Skeleton,
    animation::{Event as SpineEvent, state::StateEvent},
    render::SkeletonRenderer,
};
use std::sync::Arc;

/// Per-instance runtime state. The game renderer keeps its pool on ECS children
/// instead of storing asset handles for each command here.
pub struct SpineSkeletonState {
    pub skeleton: Skeleton,
    pub animation_state: AnimationState,
    /// Commands from the last rendered pose, retained between frames.
    pub renderer: SkeletonRenderer,
    /// Keyframes accumulated until [`drain_spine_events`] runs.
    pub events: Vec<SpineEvent>,
    /// One mesh per peak command, index-parallel with children and materials.
    #[cfg(not(feature = "game"))]
    pub meshes: Vec<Handle<Mesh>>,
    #[cfg(not(feature = "game"))]
    pub materials: Vec<Handle<crate::SpineMaterial>>,
    #[cfg(not(feature = "game"))]
    pub materials_3d: Vec<Handle<crate::SpineMaterial3d>>,
    #[cfg(not(feature = "game"))]
    pub children: Vec<Entity>,
}

impl SpineSkeletonState {
    /// Use the same immutable data for both the skeleton and its tracks.
    pub fn new(state_data: Arc<AnimationStateData>) -> Self {
        let mut skeleton = Skeleton::new(Arc::clone(state_data.data()));
        skeleton.update_world_transform(Physics::None);
        Self {
            skeleton,
            animation_state: AnimationState::new(state_data),
            renderer: SkeletonRenderer::new(),
            events: Vec::new(),
            #[cfg(not(feature = "game"))]
            meshes: Vec::new(),
            #[cfg(not(feature = "game"))]
            materials: Vec::new(),
            #[cfg(not(feature = "game"))]
            materials_3d: Vec::new(),
            #[cfg(not(feature = "game"))]
            children: Vec::new(),
        }
    }

    /// Advance the tracks and apply the new pose, leaving geometry generation to the renderer.
    pub fn update(&mut self, dt: f32, physics: Physics) {
        self.animation_state.update(dt);
        self.animation_state
            .apply(&mut self.skeleton, &mut self.events);
        self.skeleton.update(dt);
        self.skeleton.update_world_transform(physics);
    }

    pub(crate) fn advance_events(&mut self, dt: f32) {
        self.animation_state.update(dt);
        self.animation_state.apply_events(&mut self.events);
        self.skeleton.update(dt);
    }
}

/// A track lifecycle or authored event emitted by an animation state.
#[derive(Message, Debug, Clone)]
pub struct SpineStateEvent {
    /// The skeleton entity.
    pub entity: Entity,
    pub event: StateEvent,
}

/// A keyframe event from the skeleton on `entity`. The same event also
/// arrives as a [`SpineStateEvent`] with `EventType::Event`; this message is
/// for readers that want only keyframes.
#[derive(Message, Debug, Clone)]
pub struct SpineKeyframeEvent {
    /// The skeleton entity.
    pub entity: Entity,
    pub event: SpineEvent,
}

/// Drains each skeleton's state and keyframe events into
/// [`SpineStateEvent`] and [`SpineKeyframeEvent`] messages.
pub fn drain_spine_events(
    #[cfg(feature = "game")] mut query: Query<(Entity, &mut Spine)>,
    #[cfg(not(feature = "game"))] mut query: Query<(Entity, &mut crate::SpineSkeleton)>,
    mut events: Local<Vec<StateEvent>>,
    mut state_writer: MessageWriter<SpineStateEvent>,
    mut keyframe_writer: MessageWriter<SpineKeyframeEvent>,
) {
    for (entity, mut sk) in &mut query {
        #[cfg(feature = "game")]
        // Draining notifications is not a pose edit.
        let state = &mut sk.bypass_change_detection().0;
        #[cfg(not(feature = "game"))]
        let Some(state) = sk.bypass_change_detection().state.as_mut() else {
            continue;
        };
        state.animation_state.drain_events_into(&mut events);
        for event in events.drain(..) {
            state_writer.write(SpineStateEvent { entity, event });
        }
        for event in state.events.drain(..) {
            keyframe_writer.write(SpineKeyframeEvent { entity, event });
        }
    }
}
