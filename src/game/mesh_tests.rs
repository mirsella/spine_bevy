use super::*;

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
        assert!(app.world().resource::<Assets<Mesh>>().is_empty());
    }
    app.world_mut()
        .entity_mut(root)
        .remove::<SkeletonDataHandle>();
    app.update();
    assert_eq!(meshes.iter(app.world()).count(), 0);
}
