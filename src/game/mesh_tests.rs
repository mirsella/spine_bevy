use super::*;

fn hidden_track(track_end: f32) -> (App, Entity) {
    let atlas =
        spine_runtime::Atlas::parse("page.png\nsize: 16,16\nsquare\nbounds: 0,0,16,16\n").unwrap();
    let data = Arc::new(
        atlas
            .read_json(
                br#"{
        "skeleton":{"spine":"4.3.0"},
        "bones":[{"name":"root"}],
        "slots":[{"name":"slot","bone":"root","attachment":"square"}],
        "skins":[{"name":"default","attachments":{"slot":{"square":{"width":16,"height":16}}}}],
        "events":{"step":{}},
        "animations":{"move":{
            "bones":{"root":{"translate":[{"x":0},{"time":1,"x":100}]}},
            "events":[{"time":0.4,"name":"step"}]
        }}
    }"#,
            )
            .unwrap(),
    );
    let mut controller = SpineSkeletonState::new(Arc::new(AnimationStateData::new(data)));
    controller
        .animation_state
        .play(0, "move", true)
        .unwrap()
        .track_end = track_end;
    let mut app = App::new();
    let mut time = Time::<()>::default();
    time.advance_by(std::time::Duration::from_millis(250));
    app.insert_resource(time).add_systems(
        Update,
        (mesh::tick_spine_skeletons, mesh::prepare_geometry).chain(),
    );
    let root = app
        .world_mut()
        .spawn((
            Spine(controller),
            SpineSettings::default().without_bone_entities(),
            SpineMeshesUpdateState::default(),
            Visibility::Hidden,
        ))
        .id();
    app.world_mut().spawn((SpineMeshes, ChildOf(root)));
    (app, root)
}

#[test]
fn finite_track_resets_before_removal_while_hidden() {
    let (mut app, root) = hidden_track(0.5);
    app.update();
    app.update();
    app.update();
    app.world_mut().entity_mut(root).insert(Visibility::Visible);
    app.update();
    let spine = app.world().get::<Spine>(root).unwrap();
    assert!(spine.animation_state.current(0).is_none());
    assert_eq!(spine.skeleton.bones[0].applied().world_x, 0.);
}

#[test]
fn disabled_cache_keeps_hidden_gameplay_bones_current() {
    let (mut app, root) = hidden_track(f32::MAX);
    app.update();
    app.update();
    app.world_mut()
        .entity_mut(root)
        .insert(SpinePoseCache::Disabled);
    app.update();
    let spine = app.world().get::<Spine>(root).unwrap();
    assert_eq!(spine.skeleton.bones[0].applied().world_x, 75.);
    assert_eq!(spine.events.len(), 1);
}

#[test]
fn hidden_track_advances_events_then_reposes_and_paused_edits_invalidate_geometry() {
    let (mut app, root) = hidden_track(f32::MAX);
    let x = |app: &App| {
        app.world().get::<Spine>(root).unwrap().skeleton.bones[0]
            .applied()
            .world_x
    };
    let wrote = |app: &App| {
        app.world()
            .get::<SpineMeshesUpdateState>(root)
            .unwrap()
            .pending_draws
            .is_some()
    };
    app.update();
    assert!(wrote(&app));
    assert_eq!(x(&app), 25.);
    app.update();
    assert!(!wrote(&app));
    assert_eq!(x(&app), 25.);
    assert_eq!(app.world().get::<Spine>(root).unwrap().events.len(), 1);
    app.world_mut().entity_mut(root).insert(Visibility::Visible);
    app.update();
    assert!(wrote(&app));
    assert_eq!(x(&app), 75.);
    assert_eq!(app.world().get::<Spine>(root).unwrap().events.len(), 1);
    app.world_mut()
        .get_mut::<SpineSettings>(root)
        .unwrap()
        .update_meshes_when_invisible = true;
    app.world_mut()
        .get_mut::<Spine>(root)
        .unwrap()
        .animation_state
        .time_scale = 0.;
    app.update();
    app.update();
    assert!(!wrote(&app));
    assert_eq!(x(&app), 75.);
    app.world_mut()
        .get_mut::<Spine>(root)
        .unwrap()
        .animation_state
        .current_mut(0)
        .unwrap()
        .track_time = 0.125;
    app.update();
    assert!(wrote(&app));
    assert_eq!(x(&app), 12.5);
}

// Two slots that normally batch together; separating them exercises pool growth
// without relying on an external atlas or on the render sub-app.
#[test]
fn direct_mesh_pool_draws_immediately_and_reuses_peak_capacity() {
    let mut atlas = Atlas::parse(
        b"page.png\nsize: 16,16\nsquare\nbounds: 0,0,16,16\n",
        std::path::Path::new("cards"),
    )
    .unwrap();
    atlas.images[0] = Some(Handle::default());
    let data = atlas
        .atlas
        .read_json(
            br#"{
        "skeleton":{"spine":"4.3.0"},
        "bones":[{"name":"root"}],
        "slots":[
            {"name":"back","bone":"root","attachment":"square"},
            {"name":"front","bone":"root","attachment":"square","color":"ff0000ff"}
        ],
        "skins":[{"name":"default","attachments":{
            "back":{"square":{"width":16,"height":16}},
            "front":{"square":{"width":16,"height":16}}
        }}]
    }"#,
        )
        .unwrap();
    let mut app = App::new();
    app.init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<Atlas>>()
        .init_resource::<Assets<SkeletonData>>()
        .add_message::<SpineReadyEvent>()
        .add_systems(
            Update,
            (
                spine_cleanup_removed_handles,
                spine_initialize,
                mesh::prepare_geometry,
                mesh::grow_pool,
                mesh::write_geometry,
            )
                .chain(),
        );
    let atlas_handle = app.world_mut().resource_mut::<Assets<Atlas>>().add(atlas);
    let handle = app
        .world_mut()
        .resource_mut::<Assets<SkeletonData>>()
        .add(SkeletonData {
            kind: SkeletonDataKind::JsonFile(default()),
            status: SkeletonDataStatus::Loaded(Arc::new(data)),
            premultiplied_alpha: false,
            atlas_handle,
        });
    let root = app
        .world_mut()
        .spawn((
            SkeletonDataHandle(handle),
            SpineSettings {
                direct_2d_rendering: true,
                update_meshes_when_invisible: true,
                spawn_bone_entities: false,
                ..default()
            },
            RenderLayers::layer(3),
        ))
        .id();
    let mut meshes = app
        .world_mut()
        .query_filtered::<(&SpineMesh, &Visibility, &RenderLayers), With<SpineDirectMesh>>();
    for (drawer, total, active) in [
        (SpineDrawer::Combined, 1, 1),
        (SpineDrawer::Separated, 2, 2),
        (SpineDrawer::Combined, 2, 1),
        (SpineDrawer::None, 2, 0),
        (SpineDrawer::Separated, 2, 2),
    ] {
        app.world_mut()
            .get_mut::<SpineSettings>(root)
            .unwrap()
            .drawer = drawer;
        app.update();
        assert_eq!(meshes.iter(app.world()).count(), total);
        assert_eq!(
            meshes
                .iter(app.world())
                .filter(|(mesh, visibility, layers)| {
                    assert_eq!(**layers, RenderLayers::layer(3));
                    let visible = **visibility != Visibility::Hidden;
                    assert_eq!(
                        visible,
                        matches!(mesh.state, SpineMeshState::Renderable { .. })
                    );
                    visible
                })
                .count(),
            active
        );
        // All direct helpers share a single, immutable Material2d layout.
        assert_eq!(app.world().resource::<Assets<Mesh>>().len(), 1);
    }
    let mut settings = app.world_mut().get_mut::<SpineSettings>(root).unwrap();
    settings.direct_2d_rendering = false;
    settings.drawer = SpineDrawer::Combined;
    app.update();
    assert_eq!(meshes.iter(app.world()).count(), 0);
    let mut regular = app.world_mut().query_filtered::<&Mesh2d, With<SpineMesh>>();
    let mesh = regular.single(app.world()).unwrap();
    let asset = app.world().resource::<Assets<Mesh>>().get(&mesh.0).unwrap();
    let Some(VertexAttributeValues::Float32x4(colors)) = asset.attribute(Mesh::ATTRIBUTE_COLOR)
    else {
        panic!("missing light tints");
    };
    assert_eq!(&colors[..4], &[[1.; 4]; 4]);
    assert_eq!(&colors[4..], &[[1., 0., 0., 1.]; 4]);
    let mut settings = app.world_mut().get_mut::<SpineSettings>(root).unwrap();
    settings.direct_2d_rendering = true;
    settings.drawer = SpineDrawer::Separated;
    app.update();
    assert_eq!(meshes.iter(app.world()).count(), 2);
    app.world_mut()
        .entity_mut(root)
        .remove::<SkeletonDataHandle>();
    app.update();
    assert_eq!(meshes.iter(app.world()).count(), 0);
}
