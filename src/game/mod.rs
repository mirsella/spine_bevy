//! A Bevy plugin for Spine 4.3
//!
//! Add [`SpinePlugin`] to your Bevy app and spawn a [`SkeletonDataHandle`] to get started!

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

pub use self::{assets::*, crossfades::Crossfades, handle::*};
use self::{
    assets::{AtlasLoader, SkeletonJsonLoader},
    materials::{DARK_COLOR_ATTRIBUTE, SHADER_HANDLE, SpineMaterialPlugin},
    textures::{SpineAtlasStatus, SpineTextures},
};
pub use crate::SpineSkeletonState as SkeletonController;
use bevy::{
    asset::{AssetPath, RenderAssetUsages, load_internal_binary_asset},
    camera::{primitives::Aabb, visibility::RenderLayers},
    ecs::hierarchy::ChildSpawnerCommands,
    mesh::{Indices, MeshVertexAttribute, VertexAttributeValues},
    prelude::*,
    render::{
        batching::NoAutomaticBatching,
        render_resource::{PrimitiveTopology, VertexFormat},
    },
    sprite_render::Material2dPlugin,
};
pub use direct_render::SpineDirectMaterial2dPlugin;
use direct_render::SpineDirectMesh;
use materials::{
    SpineAdditiveMaterial, SpineAdditivePmaMaterial, SpineMaterialInfo, SpineMultiplyMaterial,
    SpineMultiplyPmaMaterial, SpineNormalMaterial, SpineNormalPmaMaterial, SpineScreenMaterial,
    SpineScreenPmaMaterial,
};
pub use spine_runtime::Color;
use spine_runtime::{AnimationStateData, Skeleton, data::BoneId as BoneHandle};
pub use textures::{SpineAssetLoadFailedEvent, SpineTexturePathResolver};
/// System sets for Spine systems.
#[derive(Debug, Hash, PartialEq, Eq, Clone, Copy, SystemSet)]
pub enum SpineSystem {
    /// Loads [`SkeletonData`] assets which must exist before a [`SkeletonDataHandle`] can fully
    /// load. A skeleton reaches [`SkeletonDataStatus::Loaded`] only after all atlas page images
    /// are ready.
    Load,
    /// Initializes loaded [`SkeletonDataHandle`] entities and their render helpers.
    Initialize,
    /// Advances all animations and processes Spine events (see [`SpineStateEvent`]).
    UpdateAnimation,
    /// Updates all Spine meshes.
    UpdateMeshes,
    /// Updates all Spine materials.
    UpdateMaterials,
}

/// Helper sets for interacting with Spine systems.
#[derive(Debug, Hash, PartialEq, Eq, Clone, Copy, SystemSet)]
pub enum SpineSet {
    /// Occurs after initialization commands are flushed but before Spine update systems.
    ///
    /// Readers of [`SpineReadyEvent`] in this set are guaranteed to observe the applied [`Spine`]
    /// component and helper entities, and can configure a newly initialized skeleton before its
    /// first update.
    OnReady,
    /// A helper Set occuring after [`SpineSystem::UpdateAnimation`] but before
    /// [`SpineSystem::UpdateMeshes`], so that systems can handle events immediately after the
    /// skeleton updates but before it renders.
    OnEvent,
    /// A helper set occuring simultaneously with [`SpineSystem::UpdateMeshes`], useful for custom
    /// mesh creation when using [`SpineDrawer::None`].
    OnUpdateMesh,
    /// The canonical phase for consumers to insert or replace [`SkeletonDataHandle`].
    ///
    /// This phase runs after [`SpineSystem::Load`] and before [`SpineSystem::Initialize`]. Deferred
    /// commands from systems in this set are flushed automatically before initialization. If the
    /// referenced [`SkeletonData`] is already [`SkeletonDataStatus::Loaded`], the new skeleton is
    /// initialized, animated, meshed, and made available to Bevy's transform/visibility propagation
    /// and render extraction in the same app frame. Asynchronously loading data remains explicitly
    /// loading and cannot render in that frame.
    Prepare,
}

/// Add Spine support to Bevy.
///
/// ```
/// # use bevy::prelude::*;
/// # use spine_bevy::SpinePlugin;
/// # fn doc() {
/// App::new()
///     .add_plugins(DefaultPlugins)
///     .add_plugins(SpinePlugin::default())
///     // ...
///     .run();
/// # }
/// ```
#[derive(Debug, Clone, Copy)]
pub struct SpinePlugin {
    built_in_materials: bool,
}

impl SpinePlugin {
    /// Avoids registering the built-in material pipelines when an application supplies every
    /// Spine material itself.
    pub fn without_built_in_materials() -> Self {
        Self {
            built_in_materials: false,
        }
    }
}

impl Default for SpinePlugin {
    fn default() -> Self {
        Self {
            built_in_materials: true,
        }
    }
}

impl Plugin for SpinePlugin {
    fn build(&self, app: &mut App) {
        if self.built_in_materials {
            app.add_plugins((
                Material2dPlugin::<SpineNormalMaterial>::default(),
                Material2dPlugin::<SpineAdditiveMaterial>::default(),
                Material2dPlugin::<SpineMultiplyMaterial>::default(),
                Material2dPlugin::<SpineScreenMaterial>::default(),
                Material2dPlugin::<SpineNormalPmaMaterial>::default(),
                Material2dPlugin::<SpineAdditivePmaMaterial>::default(),
                Material2dPlugin::<SpineMultiplyPmaMaterial>::default(),
                Material2dPlugin::<SpineScreenPmaMaterial>::default(),
            ))
            .add_plugins((
                SpineMaterialPlugin::<SpineNormalMaterial>::default(),
                SpineMaterialPlugin::<SpineAdditiveMaterial>::default(),
                SpineMaterialPlugin::<SpineMultiplyMaterial>::default(),
                SpineMaterialPlugin::<SpineScreenMaterial>::default(),
                SpineMaterialPlugin::<SpineNormalPmaMaterial>::default(),
                SpineMaterialPlugin::<SpineAdditivePmaMaterial>::default(),
                SpineMaterialPlugin::<SpineMultiplyPmaMaterial>::default(),
                SpineMaterialPlugin::<SpineScreenPmaMaterial>::default(),
            ))
            .add_plugins((
                direct_render::SpineDirectMaterial2dPlugin::<SpineNormalMaterial>::default(),
                direct_render::SpineDirectMaterial2dPlugin::<SpineAdditiveMaterial>::default(),
                direct_render::SpineDirectMaterial2dPlugin::<SpineMultiplyMaterial>::default(),
                direct_render::SpineDirectMaterial2dPlugin::<SpineScreenMaterial>::default(),
                direct_render::SpineDirectMaterial2dPlugin::<SpineNormalPmaMaterial>::default(),
                direct_render::SpineDirectMaterial2dPlugin::<SpineAdditivePmaMaterial>::default(),
                direct_render::SpineDirectMaterial2dPlugin::<SpineMultiplyPmaMaterial>::default(),
                direct_render::SpineDirectMaterial2dPlugin::<SpineScreenPmaMaterial>::default(),
            ));
        }

        app.add_plugins(direct_render::SpineDirectRenderPlugin)
            .register_type::<Crossfades>()
            .register_type::<SkeletonDataHandle>()
            .register_type::<Spine>()
            .register_type::<SpineBone>()
            .register_type::<SpineMeshes>()
            .register_type::<SpineMesh>()
            .register_type::<SpineMeshState>()
            .register_type::<SpineSettings>()
            .register_type::<SpineDrawer>()
            .init_resource::<SpineTexturePathResolver>()
            .insert_resource(SpineTextures::init())
            .add_message::<SpineAssetLoadFailedEvent>()
            .init_asset::<Atlas>()
            .init_asset::<SkeletonJson>()
            .init_asset::<SkeletonBinary>()
            .init_asset::<SkeletonData>()
            .register_asset_reflect::<Atlas>()
            .register_asset_reflect::<SkeletonJson>()
            .register_asset_reflect::<SkeletonBinary>()
            .register_asset_reflect::<SkeletonData>()
            .init_asset_loader::<AtlasLoader>()
            .init_asset_loader::<SkeletonJsonLoader>()
            .init_asset_loader::<SkeletonBinaryLoader>()
            .add_message::<SpineReadyEvent>()
            .add_message::<crate::SpineStateEvent>()
            .add_message::<crate::SpineKeyframeEvent>()
            .configure_sets(
                Update,
                (
                    SpineSystem::Load,
                    SpineSet::Prepare,
                    SpineSystem::Initialize,
                    SpineSet::OnReady,
                    SpineSystem::UpdateAnimation,
                    SpineSet::OnEvent,
                )
                    .chain(),
            )
            .configure_sets(
                Update,
                (SpineSystem::UpdateMeshes, SpineSet::OnUpdateMesh)
                    .after(SpineSet::OnEvent)
                    .before(SpineSystem::UpdateMaterials),
            )
            .add_systems(
                Update,
                (
                    spine_load.in_set(SpineSystem::Load),
                    ApplyDeferred
                        .after(SpineSet::Prepare)
                        .before(SpineSystem::Initialize),
                    spine_cleanup_removed_handles.in_set(SpineSystem::Initialize),
                    spine_initialize.in_set(SpineSystem::Initialize),
                    ApplyDeferred
                        .after(SpineSystem::Initialize)
                        .before(SpineSet::OnReady),
                    (mesh::tick_spine_skeletons, crate::drain_spine_events)
                        .chain()
                        .in_set(SpineSystem::UpdateAnimation),
                    (
                        mesh::prepare_geometry,
                        mesh::grow_pool,
                        mesh::write_geometry,
                    )
                        .chain()
                        .in_set(SpineSystem::UpdateMeshes)
                        .in_set(SpineSet::OnUpdateMesh),
                ),
            )
            .add_systems(PostUpdate, textures::adjust_spine_textures);

        load_internal_binary_asset!(
            app,
            SHADER_HANDLE,
            "spine.wgsl",
            |bytes: &[u8], path: String| Shader::from_wgsl(
                std::str::from_utf8(bytes).unwrap().to_owned(),
                path
            )
        );
    }
}

/// A live Spine [`SkeletonController`] [`Component`], ready to be manipulated.
///
/// This component does not exist immediately when an entity is spawned with
/// [`SkeletonDataHandle`], since Spine assets may not yet be loaded. Querying for this component
/// type guarantees that all entities containing it have a Spine rig that is ready to use.
#[derive(Component, Reflect)]
#[reflect(Component, from_reflect = false)]
pub struct Spine(#[reflect(ignore)] pub SkeletonController);

/// When loaded, a [`Spine`] entity has children entities attached to it, each containing this
/// component.
///
/// To disable creation of these child entities, see [`SpineSettings::without_bone_entities`].
#[derive(Component, Debug, Reflect)]
#[reflect(Component, Debug, from_reflect = false)]
pub struct SpineBone {
    pub spine_entity: Entity,
    #[reflect(ignore)]
    pub handle: BoneHandle,
    pub name: String,
    #[reflect(ignore)]
    pub parent: Option<SpineBoneParent>,
}

#[derive(Debug)]
pub struct SpineBoneParent {
    pub entity: Entity,
    pub handle: BoneHandle,
}

#[derive(Component, Clone, Reflect)]
#[reflect(Component, Clone)]
pub struct SpineMeshes;

#[derive(Component, Default, Clone, Copy)]
struct SpineMeshesUpdateState {
    has_renderable_geometry: bool,
    write: bool,
    dirty: bool,
    pose_deferred: bool,
    // `None` means no mesh update has been attempted yet.
    culled_frames: Option<u32>,
}

/// Keep bone and slot poses current even when the renderer is culled. Use on
/// skeletons whose poses drive other entities between animation and rendering.
#[derive(Component, Default)]
pub struct SpineAlwaysPose;

/// Marker component for child entities containing [`Mesh`] components for Spine rendering.
///
/// By default, the meshes may contain several meshes all combined into one to reduce draw calls
/// and improve performance. To interact with individual Spine meshes, see
/// [`SpineSettings::drawer`].
#[derive(Component, Debug, Clone, Reflect)]
#[reflect(opaque)]
#[reflect(Component, Debug, Clone)]
pub struct SpineMesh {
    pub spine_entity: Entity,
    pub handle: Handle<Mesh>,
    pub state: SpineMeshState,
}

/// The state of this [`SpineMesh`].
#[derive(Default, Component, Debug, Clone, Reflect)]
#[reflect(opaque)]
#[reflect(Component, Default, Debug, Clone)]
pub enum SpineMeshState {
    /// This Spine mesh contains no mesh data and should not render.
    #[default]
    Empty,
    /// This Spine mesh contains mesh data and should render.
    Renderable { info: SpineMaterialInfo },
}

impl core::ops::Deref for Spine {
    type Target = SkeletonController;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl core::ops::DerefMut for Spine {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

/// Settings for how this Spine updates and renders.
///
/// Typically set alongside [`SkeletonDataHandle`] when spawning an entity.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Reflect)]
#[reflect(Component, Debug, PartialEq, Clone)]
pub struct SpineSettings {
    /// Create child entities for the skeleton's bones.
    pub spawn_bone_entities: bool,
    /// Indicates if default Spine materials should be used (default: `true`).
    ///
    /// If `false`, a custom [`SpineMaterial`](`materials::SpineMaterial`) should be configured for
    /// this Spine.
    pub default_materials: bool,
    /// The drawer this Spine should use to create its meshes.
    pub drawer: SpineDrawer,
    /// Keep rebuilding meshes even when all mesh children are currently out of view.
    ///
    /// Defaults to `false` to reduce CPU work for large numbers of off-screen skeletons.
    /// Hidden skeletons perform one initial mesh update. Set this to `true` if off-screen meshes
    /// must stay fully up to date after that initial update.
    pub update_meshes_when_invisible: bool,
    /// Upload 2D Spine geometry through a direct render path instead of mutating [`Mesh`] assets.
    ///
    /// This avoids per-frame mesh asset events and GPU mesh re-extraction for animated skeletons.
    /// Built-in Spine materials are registered automatically by [`SpinePlugin`]; custom
    /// [`Material2d`](bevy::sprite_render::Material2d) materials also need
    /// [`SpineDirectMaterial2dPlugin<M>`](SpineDirectMaterial2dPlugin).
    pub direct_2d_rendering: bool,
}

/// Drawer methods to use in [`SpineSettings`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Reflect)]
#[reflect(Debug, PartialEq, Clone)]
pub enum SpineDrawer {
    /// Draw each slot as a separate mesh, each represented by one [`SpineMesh`].
    ///
    /// Useful if individual meshes need separate materials, z-depth, or other rendering
    /// differences. Less performant, but more versatile than [`SpineDrawer::Combined`].
    Separated,
    /// Combine multiple slots into a single mesh.
    ///
    /// The default, and most performanent drawer method. Suitable for most use cases.
    Combined,
    /// Do not update meshes at all.
    None,
}

impl Default for SpineSettings {
    fn default() -> Self {
        Self {
            spawn_bone_entities: true,
            default_materials: true,
            drawer: SpineDrawer::Combined,
            update_meshes_when_invisible: false,
            direct_2d_rendering: false,
        }
    }
}

impl SpineSettings {
    /// Disables creation of [`SpineBone`] child entities. Renderable mesh children are unaffected.
    pub fn without_bone_entities(mut self) -> Self {
        self.spawn_bone_entities = false;
        self
    }
}

/// A [`Message`] sent when a skeleton has initialized.
///
/// Initialization uses deferred commands. Systems reading this message in [`SpineSet::OnReady`]
/// run after those commands are applied, so the entity's [`Spine`] component, mesh helpers, and
/// optional bone helpers are available before its first [`SkeletonController`] update.
#[derive(Debug, Clone, Message)]
pub struct SpineReadyEvent {
    /// The entity containing the [`Spine`] component.
    pub entity: Entity,
    /// A list of all bones (if spawned, see [`SpineBone`]).
    pub bones: HashMap<String, Entity>,
}
#[allow(clippy::too_many_arguments)]
fn spine_load(
    mut skeleton_data_assets: ResMut<Assets<SkeletonData>>,
    mut skeleton_data_events: MessageReader<AssetEvent<SkeletonData>>,
    mut atlas_events: MessageReader<AssetEvent<Atlas>>,
    mut json_events: MessageReader<AssetEvent<SkeletonJson>>,
    mut binary_events: MessageReader<AssetEvent<SkeletonBinary>>,
    mut image_events: MessageReader<AssetEvent<Image>>,
    mut terminal_failures: MessageReader<SpineAssetLoadFailedEvent>,
    mut atlases: ResMut<Assets<Atlas>>,
    mut images: ResMut<Assets<Image>>,
    jsons: Res<Assets<SkeletonJson>>,
    binaries: Res<Assets<SkeletonBinary>>,
    mut spine_textures: ResMut<SpineTextures>,
    asset_server: Res<AssetServer>,
    path_resolver: Res<SpineTexturePathResolver>,
    mut previous_texture_revision: Local<Option<u64>>,
) {
    let skeleton_data_changed = skeleton_data_events.read().next().is_some();
    let json_changed = json_events.read().next().is_some();
    let binary_changed = binary_events.read().next().is_some();
    let image_changed = image_events.read().next().is_some();
    let mut changed_atlases = HashSet::new();
    let mut removed_atlases = HashSet::new();
    for event in atlas_events.read() {
        match event {
            AssetEvent::Added { id }
            | AssetEvent::Modified { id }
            | AssetEvent::LoadedWithDependencies { id } => {
                changed_atlases.insert(*id);
                removed_atlases.remove(id);
            }
            AssetEvent::Removed { id } => {
                changed_atlases.remove(id);
                removed_atlases.insert(*id);
            }
            AssetEvent::Unused { .. } => {}
        }
    }
    let dependency_assets_changed = skeleton_data_changed
        || !changed_atlases.is_empty()
        || !removed_atlases.is_empty()
        || json_changed
        || binary_changed
        || image_changed;

    let reset_paths = if dependency_assets_changed {
        spine_textures.clear_successfully_loaded(&asset_server)
    } else {
        Vec::new()
    };
    reset_skeleton_data_statuses(
        &mut skeleton_data_assets,
        &asset_server,
        &spine_textures,
        &reset_paths,
    );

    // Atlas page handles are resolved before skeleton data is parsed. The atlas readiness state is
    // advanced by image asset events in `adjust_spine_textures`, so this stays an O(1) state lookup
    // per skeleton instead of repeatedly scanning every atlas page.
    let texture_revision = spine_textures.update(
        asset_server.as_ref(),
        &mut atlases,
        &mut images,
        &path_resolver,
        &changed_atlases,
        &removed_atlases,
    );

    let mut terminal_failure_received = false;
    for failure in terminal_failures.read() {
        terminal_failure_received = true;
        error!(
            id = ?failure.id,
            path = %failure.path,
            error = %failure.error,
            "Spine asset failed terminally"
        );
        spine_textures.record_terminal_failure(&failure.path);
    }

    let textures_changed = previous_texture_revision
        .replace(texture_revision)
        .is_none_or(|previous| previous != texture_revision);
    if !dependency_assets_changed
        && !textures_changed
        && !terminal_failure_received
        && reset_paths.is_empty()
    {
        return;
    }

    let mut status_updates = Vec::new();
    for (id, skeleton_data_asset) in skeleton_data_assets.iter() {
        let SkeletonData {
            atlas_handle,
            kind,
            status,
            ..
        } = skeleton_data_asset;
        if skeleton_data_has_terminal_failure(skeleton_data_asset, &asset_server, &spine_textures) {
            status_updates.push((id, SkeletonDataStatus::Failed, None));
            continue;
        }
        if matches!(status, SkeletonDataStatus::Failed) {
            continue;
        }

        let Some(atlas) = atlases.get(atlas_handle) else {
            if matches!(status, SkeletonDataStatus::Loaded(_)) {
                status_updates.push((id, SkeletonDataStatus::Loading, None));
            }
            continue;
        };

        let atlas_ready = match spine_textures.atlas_status(atlas_handle) {
            Some(SpineAtlasStatus::Loaded) => true,
            Some(SpineAtlasStatus::Loading) => atlas.atlas.pages.first().is_none(),
            Some(SpineAtlasStatus::Failed) => {
                error!(
                    atlas = ?atlas_handle,
                    "Spine atlas page image failed to load or prepare"
                );
                status_updates.push((id, SkeletonDataStatus::Failed, None));
                continue;
            }
            None if atlas.atlas.pages.first().is_none() => true,
            None => {
                trace!(
                    atlas = ?atlas_handle,
                    "Spine atlas page readiness is not registered yet"
                );
                false
            }
        };
        if !atlas_ready {
            if matches!(status, SkeletonDataStatus::Loaded(_)) {
                status_updates.push((id, SkeletonDataStatus::Loading, None));
            }
            continue;
        }
        if matches!(status, SkeletonDataStatus::Loaded(_)) {
            continue;
        }

        let premultiplied_alpha = atlas.atlas.pages.first().map(|page| page.pma);
        let next_status = match kind {
            SkeletonDataKind::JsonFile(json_handle) => {
                let Some(json) = jsons.get(json_handle) else {
                    continue;
                };
                match atlas.atlas.read_json(&json.json) {
                    Ok(skeleton_data) => SkeletonDataStatus::Loaded(Arc::new(skeleton_data)),
                    Err(err) => {
                        error!("Failed to load Spine JSON skeleton data: {err}");
                        SkeletonDataStatus::Failed
                    }
                }
            }
            SkeletonDataKind::BinaryFile(binary_handle) => {
                let Some(binary) = binaries.get(binary_handle) else {
                    continue;
                };
                match atlas.atlas.read_binary(&binary.binary) {
                    Ok(skeleton_data) => SkeletonDataStatus::Loaded(Arc::new(skeleton_data)),
                    Err(err) => {
                        error!("Failed to load Spine binary skeleton data: {err}");
                        SkeletonDataStatus::Failed
                    }
                }
            }
        };
        status_updates.push((id, next_status, premultiplied_alpha));
    }

    for (id, status, premultiplied_alpha) in status_updates {
        let Some(skeleton_data_asset) = skeleton_data_assets.get_mut_untracked(id) else {
            warn!(id = ?id, "Spine skeleton disappeared before its load status could be updated");
            continue;
        };
        if let Some(premultiplied_alpha) = premultiplied_alpha
            && skeleton_data_asset.premultiplied_alpha != premultiplied_alpha
        {
            skeleton_data_asset.premultiplied_alpha = premultiplied_alpha;
        }
        if matches!(
            (&skeleton_data_asset.status, &status),
            (SkeletonDataStatus::Loading, SkeletonDataStatus::Loading)
                | (SkeletonDataStatus::Failed, SkeletonDataStatus::Failed)
        ) {
            continue;
        }
        skeleton_data_asset.status = status;
    }
}

fn reset_skeleton_data_statuses(
    skeleton_data_assets: &mut Assets<SkeletonData>,
    asset_server: &AssetServer,
    spine_textures: &SpineTextures,
    reset_paths: &[AssetPath<'static>],
) {
    if reset_paths.is_empty() {
        return;
    }
    let reset_ids: Vec<_> = skeleton_data_assets
        .iter()
        .filter_map(|(id, skeleton_data)| {
            (matches!(skeleton_data.status, SkeletonDataStatus::Failed)
                && reset_paths.iter().any(|path| {
                    skeleton_data_uses_path(skeleton_data, asset_server, path)
                        || spine_textures.atlas_uses_path(&skeleton_data.atlas_handle, path)
                }))
            .then_some(id)
        })
        .collect();
    for id in reset_ids {
        let Some(skeleton_data) = skeleton_data_assets.get_mut_untracked(id) else {
            continue;
        };
        skeleton_data.status = SkeletonDataStatus::Loading;
    }
}

fn skeleton_data_has_terminal_failure(
    skeleton_data: &SkeletonData,
    asset_server: &AssetServer,
    spine_textures: &SpineTextures,
) -> bool {
    [
        skeleton_data.atlas_handle.id().untyped(),
        match &skeleton_data.kind {
            SkeletonDataKind::JsonFile(handle) => handle.id().untyped(),
            SkeletonDataKind::BinaryFile(handle) => handle.id().untyped(),
        },
    ]
    .into_iter()
    .filter_map(|id| asset_server.get_path(id))
    .any(|path| spine_textures.has_terminal_failure(&path))
}

fn skeleton_data_uses_path(
    skeleton_data: &SkeletonData,
    asset_server: &AssetServer,
    path: &AssetPath<'_>,
) -> bool {
    [
        skeleton_data.atlas_handle.id().untyped(),
        match &skeleton_data.kind {
            SkeletonDataKind::JsonFile(handle) => handle.id().untyped(),
            SkeletonDataKind::BinaryFile(handle) => handle.id().untyped(),
        },
    ]
    .into_iter()
    .filter_map(|id| asset_server.get_path(id))
    .any(|dependency_path| dependency_path == *path)
}

#[derive(Component)]
#[relationship(relationship_target = SpineHelpers)]
struct SpineHelperOf(Entity);

#[derive(Component, Default)]
#[relationship_target(relationship = SpineHelperOf, linked_spawn)]
struct SpineHelpers(Vec<Entity>);

fn clear_spine_runtime(spine_entity: Entity, commands: &mut Commands) {
    if let Ok(mut root) = commands.get_entity(spine_entity) {
        root.despawn_related::<SpineHelpers>()
            .remove::<(Spine, SpineHelpers, SpineMeshesUpdateState)>();
    }
}

fn spine_cleanup_removed_handles(
    mut removed_handles: RemovedComponents<SkeletonDataHandle>,
    runtime_roots: Query<(Has<Spine>, Has<SpineHelpers>), Without<SkeletonDataHandle>>,
    mut commands: Commands,
) {
    for entity in removed_handles.read() {
        let Ok((has_spine, has_helpers)) = runtime_roots.get(entity) else {
            continue;
        };
        if !has_spine && !has_helpers {
            continue;
        }
        clear_spine_runtime(entity, &mut commands);
    }
}

#[allow(clippy::type_complexity)]
fn spine_initialize(
    skeleton_query: Query<(
        Entity,
        Ref<SkeletonDataHandle>,
        &SpineSettings,
        Option<&Crossfades>,
        Option<&RenderLayers>,
        Has<Spine>,
        Option<&SpineHelpers>,
    )>,
    mut commands: Commands,
    mut ready_events: MessageWriter<SpineReadyEvent>,
    skeleton_data_assets: Res<Assets<SkeletonData>>,
) {
    for (spine_entity, data_handle, settings, crossfades, render_layers, has_spine, helpers) in
        &skeleton_query
    {
        if !data_handle.is_changed() && has_spine {
            continue;
        }
        if data_handle.is_changed() || helpers.is_some_and(|helpers| !helpers.is_empty()) {
            clear_spine_runtime(spine_entity, &mut commands);
        }

        let Some(skeleton_data_asset) = skeleton_data_assets.get(&data_handle.0) else {
            continue;
        };
        match &skeleton_data_asset.status {
            SkeletonDataStatus::Loaded(skeleton_data) => {
                let mut animation_state_data = AnimationStateData::new(skeleton_data.clone());
                if let Some(crossfades) = crossfades {
                    crossfades.apply(&mut animation_state_data);
                }
                let controller =
                    SkeletonController::new(skeleton_data.clone(), Arc::new(animation_state_data));
                let render_layers = render_layers.cloned();
                let mut bones = HashMap::new();
                let Ok(mut entity_commands) = commands.get_entity(spine_entity) else {
                    warn!(
                        entity = ?spine_entity,
                        "Spine finished loading, but the entity no longer exists; skipping spawn"
                    );
                    continue;
                };

                entity_commands
                    .with_children(|parent| {
                        let render_layers_for_children = render_layers.clone();
                        let mut spine_meshes_commands = parent.spawn((
                            Name::new("spine_meshes"),
                            SpineHelperOf(spine_entity),
                            SpineMeshes,
                            Transform::default(),
                            GlobalTransform::default(),
                            Visibility::default(),
                            InheritedVisibility::default(),
                            ViewVisibility::default(),
                        ));

                        if let Some(render_layers) = &render_layers_for_children {
                            spine_meshes_commands.insert(render_layers.clone());
                        }
                        if settings.spawn_bone_entities {
                            for bone in controller
                                .skeleton
                                .bones
                                .iter()
                                .filter(|b| b.parent.is_none())
                            {
                                spawn_bones(
                                    spine_entity,
                                    None,
                                    parent,
                                    &controller.skeleton,
                                    bone.data,
                                    render_layers_for_children.as_ref(),
                                    &mut bones,
                                );
                            }
                        }
                    })
                    .insert((Spine(controller), SpineMeshesUpdateState::default()));
                ready_events.write(SpineReadyEvent {
                    entity: spine_entity,
                    bones,
                });
            }
            SkeletonDataStatus::Loading | SkeletonDataStatus::Failed => {}
        }
    }
}

fn spawn_bones(
    spine_entity: Entity,
    bone_parent: Option<SpineBoneParent>,
    spawner: &mut ChildSpawnerCommands<'_>,
    skeleton: &Skeleton,
    bone: BoneHandle,
    render_layers: Option<&RenderLayers>,
    bones: &mut HashMap<String, Entity>,
) {
    let id = bone;
    let bone = &skeleton.bones[id.index()];
    let pose = bone.applied();
    let name = &skeleton.data().bones[id.index()].name;
    let mut transform = Transform::default();
    transform.translation.x = pose.x;
    transform.translation.y = pose.y;
    transform.translation.z = 0.;
    transform.rotation = Quat::from_axis_angle(Vec3::Z, pose.rotation.to_radians());
    transform.scale.x = pose.scale_x;
    transform.scale.y = pose.scale_y;
    let mut bone_entity_commands = spawner.spawn((
        Name::new(format!("spine_bone ({})", name)),
        SpineHelperOf(spine_entity),
        transform,
        GlobalTransform::default(),
        Visibility::default(),
        InheritedVisibility::default(),
        ViewVisibility::default(),
    ));

    if let Some(render_layers) = render_layers {
        bone_entity_commands.insert(render_layers.clone());
    }
    let bone_entity = bone_entity_commands
        .insert(SpineBone {
            spine_entity,
            handle: id,
            name: name.to_owned(),
            parent: bone_parent,
        })
        .with_children(|parent| {
            for child in &bone.children {
                spawn_bones(
                    spine_entity,
                    Some(SpineBoneParent {
                        entity: parent.target_entity(),
                        handle: id,
                    }),
                    parent,
                    skeleton,
                    *child,
                    render_layers,
                    bones,
                );
            }
        })
        .id();
    bones.insert(name.to_owned(), bone_entity);
}

pub mod assets;
mod crossfades;
mod direct_render;
mod handle;
pub mod materials;
mod mesh;
#[cfg(test)]
mod mesh_tests;
pub mod textures;
pub mod prelude {
    pub use super::{
        Crossfades, SkeletonController, SkeletonData, SkeletonDataHandle, Spine,
        SpineAssetLoadFailedEvent, SpineBone, SpineDirectMaterial2dPlugin, SpineMesh,
        SpineMeshState, SpinePlugin, SpineReadyEvent, SpineSet, SpineSettings, SpineSystem,
        SpineTexturePathResolver,
    };
}
