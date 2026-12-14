//! Exercise both render paths with a real, single-quad skeleton and no GPU.
#![cfg(not(feature = "game"))]
use bevy::{asset::AssetPlugin, mesh::MeshPlugin, prelude::*};
use spine_bevy::{
    SpineAtlasAsset, SpineMaterial, SpineMaterial3d, SpinePlugin, SpinePoseCache, SpineRender3d,
    SpineSkeleton, SpineSkeletonAsset, SpineSkeletonState, SpineStateEvent,
};
use spine_runtime::{
    atlas::Atlas,
    load::{AtlasAttachmentLoader, SkeletonJson},
};

fn rig() -> (App, Entity) {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        MeshPlugin,
        SpinePlugin,
    ));

    let atlas = Atlas::parse("page.png\nsize: 8,8\nquad\nbounds: 0,0,8,8\n").unwrap();
    let mut loader = AtlasAttachmentLoader::new(&atlas);
    let data = SkeletonJson::with_loader(&mut loader)
        .read_str(
            r#"{
        "bones": [{"name":"root"}],
        "slots": [{"name":"slot","bone":"root","attachment":"quad"}],
        "skins": [{"name":"default","attachments":{"slot":{"quad":{"width":8,"height":8}}}}],
        "events": {"step": {}},
        "animations": {"idle": {}, "move": {
            "bones":{"root":{"translate":[{"x":0},{"time":1,"x":100}]}},
            "events":[{"time":0.4,"name":"step"}]
        }}
    }"#,
        )
        .unwrap();
    let world = app.world_mut();
    let atlas = world
        .resource_mut::<Assets<SpineAtlasAsset>>()
        .add(SpineAtlasAsset {
            atlas: atlas.into(),
            pages: vec![Handle::default()],
        });
    let asset = world
        .resource_mut::<Assets<SpineSkeletonAsset>>()
        .add(SpineSkeletonAsset {
            data: data.into(),
            atlas,
        });
    let entity = world.spawn(SpineSkeleton::new(asset)).id();
    (app, entity)
}

fn animated_rig() -> (App, Entity) {
    let (mut app, entity) = rig();
    app.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
        std::time::Duration::from_millis(250),
    ));
    app.world_mut()
        .get_mut::<SpineSkeleton>(entity)
        .unwrap()
        .play(0, "move", true);
    (app, entity)
}

#[test]
fn hidden_pose_keeps_events_and_catches_up_on_reveal() {
    let (mut app, entity) = animated_rig();
    app.world_mut()
        .entity_mut(entity)
        .insert(Visibility::Hidden);
    app.update();
    let x = |app: &App| state(app, entity).skeleton.bones[0].applied().world_x;
    assert_eq!(x(&app), 0.);
    assert_eq!(state(&app, entity).children.len(), 1);
    app.update();
    app.update();
    assert_eq!(x(&app), 0.);
    assert_eq!(modifications::<Mesh>(&mut app), 0);
    let events = |app: &mut App| {
        app.world_mut()
            .resource_mut::<Messages<spine_bevy::SpineKeyframeEvent>>()
            .drain()
            .count()
    };
    assert_eq!(events(&mut app), 1);
    app.world_mut()
        .entity_mut(entity)
        .insert(Visibility::Visible);
    app.update();
    assert_eq!(x(&app), 75.);
    assert_eq!(events(&mut app), 0);
    app.update();
    assert_eq!(x(&app), 0.);
    assert_eq!(modifications::<Mesh>(&mut app), 2);
}

#[test]
fn disabling_the_cache_refreshes_hidden_bones_without_restarting_playback() {
    let (mut app, entity) = animated_rig();
    app.world_mut()
        .entity_mut(entity)
        .insert(Visibility::Hidden);
    app.update();
    app.update();
    let x = |app: &App| state(app, entity).skeleton.bones[0].applied().world_x;
    assert_eq!(x(&app), 0.);
    app.world_mut()
        .entity_mut(entity)
        .insert(SpinePoseCache::Disabled);
    app.update();
    assert_eq!(x(&app), 50.);
    app.update();
    assert_eq!(x(&app), 75.);
    app.world_mut()
        .entity_mut(entity)
        .insert(SpinePoseCache::default());
    app.update();
    assert_eq!(x(&app), 75.);
}

#[test]
fn finite_track_applies_its_terminal_pose_while_hidden() {
    let (mut app, entity) = animated_rig();
    app.world_mut()
        .entity_mut(entity)
        .insert(Visibility::Hidden);
    app.update();
    {
        let mut sk = app.world_mut().get_mut::<SpineSkeleton>(entity).unwrap();
        let anim = sk.animation_state_mut().unwrap();
        anim.entry_mut(anim.track(0).unwrap()).unwrap().track_end = 0.5;
    }
    app.update();
    assert_eq!(state(&app, entity).skeleton.bones[0].applied().world_x, 25.);
    app.update();
    app.update();
    assert!(state(&app, entity).animation_state.track(0).is_none());
    assert_eq!(state(&app, entity).skeleton.bones[0].applied().world_x, 0.);
}

#[test]
fn frozen_pose_reuses_mesh_until_edited_or_switched_to_3d() {
    let (mut app, entity) = animated_rig();
    app.world_mut()
        .get_mut::<SpineSkeleton>(entity)
        .unwrap()
        .time_scale = 0.;
    app.update();
    app.update();
    assert_eq!(modifications::<Mesh>(&mut app), 0);
    {
        let mut sk = app.world_mut().get_mut::<SpineSkeleton>(entity).unwrap();
        let anim = sk.animation_state_mut().unwrap();
        anim.entry_mut(anim.track(0).unwrap()).unwrap().track_time = 0.5;
    }
    app.update();
    assert_eq!(state(&app, entity).skeleton.bones[0].applied().world_x, 50.);
    assert_eq!(modifications::<Mesh>(&mut app), 1);
    app.world_mut().entity_mut(entity).insert(SpineRender3d);
    app.update();
    assert!(
        app.world()
            .get::<Mesh3d>(state(&app, entity).children[0])
            .is_some()
    );
}

#[test]
fn culled_parent_does_not_freeze_a_mesh_on_another_layer() {
    use bevy::camera::{primitives::Aabb, visibility::RenderLayers};

    let (mut app, entity) = animated_rig();
    app.world_mut().entity_mut(entity).insert((
        SpinePoseCache::Offscreen,
        Aabb::from_min_max(Vec3::splat(-4.), Vec3::new(104., 4., 4.)),
        ViewVisibility::HIDDEN,
    ));
    app.update();
    let child = state(&app, entity).children[0];
    // The mesh starts outside the layer-1 camera and moves into its view.
    app.world_mut()
        .entity_mut(child)
        .insert((RenderLayers::layer(1), ViewVisibility::HIDDEN));
    app.update();
    assert_eq!(state(&app, entity).skeleton.bones[0].applied().world_x, 25.);
    app.world_mut()
        .entity_mut(child)
        .insert(ViewVisibility::VISIBLE);
    app.update();
    assert_eq!(state(&app, entity).skeleton.bones[0].applied().world_x, 50.);
}

#[test]
fn offscreen_pose_uses_the_whole_loop_not_the_last_mesh() {
    use bevy::camera::primitives::Aabb;

    let (mut app, entity) = animated_rig();
    app.world_mut()
        .entity_mut(entity)
        .insert(SpinePoseCache::Offscreen);
    app.update();
    let child = state(&app, entity).children[0];
    app.world_mut()
        .entity_mut(child)
        .insert(ViewVisibility::HIDDEN);
    // At x=0 the quad misses a viewport around x=50. Without full bounds
    // we must keep evaluating the loop even though the child was culled.
    app.update();
    assert_eq!(state(&app, entity).skeleton.bones[0].applied().world_x, 25.);
    app.world_mut().entity_mut(entity).insert((
        Aabb::from_min_max(Vec3::splat(-4.), Vec3::new(104., 4., 4.)),
        ViewVisibility::VISIBLE,
    ));
    app.update();
    assert_eq!(state(&app, entity).skeleton.bones[0].applied().world_x, 50.);
    assert_eq!(modifications::<Mesh>(&mut app), 2);

    app.world_mut()
        .entity_mut(entity)
        .insert(ViewVisibility::HIDDEN);
    for _ in 0..60 {
        app.update();
        assert_eq!(modifications::<Mesh>(&mut app), 0);
    }
    app.world_mut()
        .entity_mut(entity)
        .insert(ViewVisibility::VISIBLE);
    app.update();
    assert_eq!(state(&app, entity).skeleton.bones[0].applied().world_x, 75.);
    assert_eq!(modifications::<Mesh>(&mut app), 1);
}

fn state(app: &App, entity: Entity) -> &SpineSkeletonState {
    app.world()
        .get::<SpineSkeleton>(entity)
        .unwrap()
        .state
        .as_ref()
        .unwrap()
}

fn modifications<A: Asset>(app: &mut App) -> usize {
    app.world_mut()
        .resource_mut::<Messages<AssetEvent<A>>>()
        .drain()
        .filter(|ev| matches!(ev, AssetEvent::Modified { .. }))
        .count()
}

#[test]
fn children_inherit_visibility_from_the_first_frame_and_survive_reuse() {
    let (mut app, entity) = rig();
    app.world_mut()
        .entity_mut(entity)
        .insert(Visibility::Hidden);
    app.update();
    let child = state(&app, entity).children[0];
    assert_eq!(
        app.world().get::<Visibility>(child),
        Some(&Visibility::Inherited)
    );
    let mesh = &app.world().get::<Mesh2d>(child).unwrap().0;
    assert_eq!(
        app.world()
            .resource::<Assets<Mesh>>()
            .get(mesh)
            .unwrap()
            .count_vertices(),
        4
    );

    for (alpha, expected) in [(0.0, Visibility::Hidden), (1.0, Visibility::Inherited)] {
        app.world_mut()
            .get_mut::<SpineSkeleton>(entity)
            .unwrap()
            .skeleton_mut()
            .unwrap()
            .slots[0]
            .posed
            .applied_mut()
            .color
            .a = alpha;
        app.update();
        assert_eq!(state(&app, entity).children, [child]);
        assert_eq!(app.world().get::<Visibility>(child), Some(&expected));
    }
}

#[test]
fn switching_pipelines_replaces_the_child_without_leaving_old_draws() {
    let (mut app, entity) = rig();
    app.update();
    let old = state(&app, entity).children[0];
    app.world_mut().entity_mut(entity).insert(SpineRender3d);
    app.update();
    let new = state(&app, entity).children[0];
    assert!(app.world().get_entity(old).is_err());
    assert!(app.world().get::<Mesh3d>(new).is_some());
    assert!(state(&app, entity).materials.is_empty());
    app.world_mut().entity_mut(entity).remove::<SpineRender3d>();
    app.update();
    assert!(app.world().get_entity(new).is_err());
    assert!(
        app.world()
            .get::<Mesh2d>(state(&app, entity).children[0])
            .is_some()
    );
}

#[test]
fn only_changed_materials_and_unpaused_meshes_are_modified() {
    for use_3d in [false, true] {
        let (mut app, entity) = rig();
        if use_3d {
            app.world_mut().entity_mut(entity).insert(SpineRender3d);
        }
        app.update();
        app.update();
        assert_eq!(modifications::<SpineMaterial>(&mut app), 0);
        assert_eq!(modifications::<SpineMaterial3d>(&mut app), 0);
        assert_eq!(modifications::<Mesh>(&mut app), 1);
        app.world_mut()
            .get_mut::<SpineSkeleton>(entity)
            .unwrap()
            .paused = true;
        app.update();
        assert_eq!(modifications::<Mesh>(&mut app), 0);
        {
            let mut sk = app.world_mut().get_mut::<SpineSkeleton>(entity).unwrap();
            sk.paused = false;
            sk.skeleton_mut().unwrap().color.a = 0.5;
        }
        app.update();
        assert_eq!(modifications::<Mesh>(&mut app), 1);
        assert_eq!(
            modifications::<SpineMaterial>(&mut app),
            usize::from(!use_3d)
        );
        assert_eq!(
            modifications::<SpineMaterial3d>(&mut app),
            usize::from(use_3d)
        );
    }
}

#[test]
fn lifecycle_events_are_delivered_once_even_when_paused() {
    let (mut app, entity) = rig();
    app.update();
    {
        let mut sk = app.world_mut().get_mut::<SpineSkeleton>(entity).unwrap();
        sk.paused = true;
        sk.play(0, "idle", false);
    }
    app.update();
    app.update();
    let events = app
        .world_mut()
        .resource_mut::<Messages<SpineStateEvent>>()
        .drain()
        .collect::<Vec<_>>();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].entity, entity);
    assert_eq!(
        events[0].event.kind,
        spine_runtime::animation::EventType::Start
    );
}
