use bevy::{
    camera::{
        primitives::Aabb,
        visibility::{NoCpuCulling, NoFrustumCulling, RenderLayers, VisibilityRange},
    },
    prelude::*,
};

use crate::native::SpineSkeletonState;

// Transform changes alone don't requeue Bevy's retained transparent meshes.
// Streamed draws refresh their depth in the render world instead.
#[derive(Component, Default)]
pub(crate) struct DrawDepth(f32);

pub(crate) fn refresh_draw_depth(
    mut draws: Query<(&GlobalTransform, &mut DrawDepth, &mut Mesh2d), Changed<GlobalTransform>>,
) {
    for (transform, mut depth, mut mesh) in &mut draws {
        let z = transform.translation().z;
        if depth.0 != z {
            depth.0 = z;
            mesh.set_changed();
        }
    }
}

/// Controls when a skeleton can reuse its last pose and meshes.
/// Hidden animations still advance and send events.
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum SpinePoseCache {
    /// Evaluate every unpaused frame. Use this when gameplay reads hidden bones.
    Disabled,
    /// Reuse a pose only while playback is frozen or the rig is hidden.
    #[default]
    HiddenAndFrozen,
    /// Also reuse the pose when Bevy culled the rig's full animation bounds
    /// last frame. Supply an [`Aabb`] covering every pose on the skeleton.
    Offscreen,
}

// Child bounds describe only the last pose. Check the full animation box
// and reject filters that could make a mesh visible independently.
pub(crate) type Culling<'w, 's> = Query<
    'w,
    's,
    (
        &'static ViewVisibility,
        Option<&'static RenderLayers>,
        Has<Aabb>,
    ),
    (
        Without<VisibilityRange>,
        Without<NoCpuCulling>,
        Without<NoFrustumCulling>,
    ),
>;

impl SpinePoseCache {
    pub(crate) fn can_reuse<'a>(
        self,
        rig: &SpineSkeletonState,
        idle: bool,
        root: Entity,
        culling: &Culling,
        children: impl FnOnce() -> Option<&'a [Entity]>,
    ) -> bool {
        if self == Self::Disabled || (!idle && self != Self::Offscreen) {
            return false;
        }
        let state = &rig.animation_state;
        if state.tracks().len() != 1 || !rig.skeleton.data().constraints.is_empty() {
            return false;
        }
        // A finite end needs a final zero-weight apply before removal.
        let Some(track) = state.current(0) else {
            return false;
        };
        if track.alpha != 1.0
            || track.delay > 0.0
            || track.track_end != f32::MAX
            || track.mixing_from.is_some()
            || track.next.is_some()
            || track.additive
            || track.is_empty_animation()
        {
            return false;
        }
        if idle {
            return true;
        }
        let Ok((visible, layers, true)) = culling.get(root) else {
            return false;
        };
        !visible.get()
            && children().is_some_and(|meshes| {
                !meshes.is_empty()
                    && meshes.iter().all(|&id| {
                        culling.get(id).is_ok_and(|(view, child_layers, _)| {
                            !view.get()
                                && child_layers.unwrap_or_default() == layers.unwrap_or_default()
                        })
                    })
            })
    }
}
