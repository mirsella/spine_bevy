use super::*;
use spine_runtime::render::{RenderCommand, RenderOptions};

fn write_spine_mesh_aabb(
    commands: &mut Commands,
    spine_mesh_entity: Entity,
    spine_mesh_aabb: &mut Option<Mut<Aabb>>,
    mesh_aabb: Aabb,
) {
    if let Some(current_aabb) = spine_mesh_aabb {
        current_aabb.set_if_neq(mesh_aabb);
    } else if let Ok(mut entity) = commands.get_entity(spine_mesh_entity) {
        entity.insert(mesh_aabb);
    }
}

fn write_mesh_indices(mesh: &mut Mesh, indices: &[u16]) {
    if let Some(Indices::U16(existing)) = mesh.indices_mut() {
        indices.clone_into(existing);
    } else {
        mesh.insert_indices(Indices::U16(indices.to_vec()));
    }
}

fn write_float32x2_attribute(mesh: &mut Mesh, attribute: MeshVertexAttribute, values: &[[f32; 2]]) {
    if let Some(VertexAttributeValues::Float32x2(existing)) = mesh.attribute_mut(attribute) {
        values.clone_into(existing);
    } else {
        mesh.insert_attribute(attribute, values.to_vec());
    }
}

fn write_float32x4_attribute(mesh: &mut Mesh, attribute: MeshVertexAttribute, values: &[[f32; 4]]) {
    if let Some(VertexAttributeValues::Float32x4(existing)) = mesh.attribute_mut(attribute) {
        values.clone_into(existing);
    } else {
        mesh.insert_attribute(attribute, values.to_vec());
    }
}

fn write_zero_normals(mesh: &mut Mesh, vertex_count: usize) {
    if let Some(VertexAttributeValues::Float32x3(existing)) =
        mesh.attribute_mut(Mesh::ATTRIBUTE_NORMAL)
    {
        existing.clear();
        existing.resize(vertex_count, [0., 0., 0.]);
    } else {
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0., 0., 0.]; vertex_count]);
    }
}

// Always build the first pose. Visibility is from the preceding frame and an
// offscreen animated pose may later move into view even on a stationary root.
pub(super) fn prepare_geometry(
    mut roots: Query<(
        &mut Spine,
        &SpineSettings,
        &InheritedVisibility,
        &Children,
        &mut SpineMeshesUpdateState,
    )>,
    groups: Query<Option<&Children>, With<SpineMeshes>>,
    visibility: Query<&ViewVisibility, With<SpineMesh>>,
) {
    roots
        .par_iter_mut()
        .for_each(|(mut spine, settings, inherited, children, mut state)| {
            state.write = false;
            if !settings.update_meshes_when_invisible && state.culled_frames.is_some() {
                if !inherited.get() {
                    return;
                }
                if state.has_renderable_geometry
                    && !children
                        .iter()
                        .filter_map(|id| groups.get(id).ok().flatten())
                        .any(|meshes| {
                            meshes
                                .iter()
                                .any(|id| visibility.get(id).is_ok_and(|v| v.get()))
                        })
                {
                    let count = state.culled_frames.get_or_insert(0);
                    *count += 1;
                    if *count < 60 {
                        return;
                    }
                }
            }
            let controller = &mut spine.0;
            controller.renderer.set_options(RenderOptions {
                merge_colors: true,
                vertex_ids: settings.drawer == SpineDrawer::Separated,
            });
            let draws = match settings.drawer {
                SpineDrawer::Combined => controller.renderer.render(&controller.skeleton),
                SpineDrawer::Separated => {
                    controller.renderer.render_unbatched(&controller.skeleton)
                }
                SpineDrawer::None => &[],
            };
            state.write = true;
            state.culled_frames = Some(0);
            state.has_renderable_geometry = !draws.is_empty();
        });
}

// Keep one helper per peak batch, not per slot. The deferred flush in the
// chain makes new helpers available to write_geometry in the same frame.
pub(super) fn grow_pool(
    mut commands: Commands,
    groups: Query<(Entity, &ChildOf, Option<&Children>, Option<&RenderLayers>), With<SpineMeshes>>,
    roots: Query<(&Spine, &SpineSettings, &SpineMeshesUpdateState)>,
    mut meshes: ResMut<Assets<Mesh>>,
) {
    for (group, parent, children, layers) in &groups {
        let spine_entity = parent.parent();
        let Ok((spine, settings, state)) = roots.get(spine_entity) else {
            continue;
        };
        if !state.write || !state.has_renderable_geometry {
            continue;
        }
        for index in children.map_or(0, |c| c.len())..spine.renderer.commands().len() {
            let handle = if settings.direct_2d_rendering {
                Handle::default()
            } else {
                meshes.add(Mesh::new(
                    PrimitiveTopology::TriangleList,
                    RenderAssetUsages::default(),
                ))
            };
            let mut child = commands.spawn((
                Name::new(format!("spine_mesh {index}")),
                ChildOf(group),
                SpineHelperOf(spine_entity),
                SpineMesh {
                    spine_entity,
                    handle: handle.clone(),
                    state: SpineMeshState::Empty,
                },
                Mesh2d(handle),
                Visibility::Hidden,
                Transform::from_xyz(0., 0., index as f32 * 0.001),
            ));
            if settings.direct_2d_rendering {
                child.insert((SpineDirectMesh::default(), NoAutomaticBatching));
            }
            if let Some(layers) = layers {
                child.insert(layers.clone());
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Buffers {
    indices: Vec<u16>,
    colors: Vec<[f32; 4]>,
    dark: Vec<[f32; 4]>,
}
impl Buffers {
    fn fill(&mut self, draw: &RenderCommand, pma: bool) {
        self.indices.clear();
        // The game's 2D pipeline expects counter-clockwise front faces.
        for &[a, b, c] in draw.indices.as_chunks::<3>().0 {
            self.indices.extend([a, c, b]);
        }
        self.colors.clear();
        self.dark.clear();
        for (&color, &dark) in draw.colors.iter().zip(&draw.dark_colors) {
            let [a, r, g, b] = color.to_be_bytes().map(|v| v as f32 / 255.);
            let [_, dr, dg, db] = dark.to_be_bytes().map(|v| v as f32 / 255.);
            let m = if pma { a } else { 1. };
            self.colors.push([r * m, g * m, b * m, a]);
            self.dark
                .push([dr * m, dg * m, db * m, if pma { 1. } else { 0. }]);
        }
    }
}
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(super) fn write_geometry(
    mut commands: Commands,
    groups: Query<(&ChildOf, &Children), With<SpineMeshes>>,
    roots: Query<(&Spine, &SkeletonDataHandle, &SpineMeshesUpdateState)>,
    mut children: Query<(
        &mut SpineMesh,
        Option<&mut SpineDirectMesh>,
        Option<&mut Aabb>,
        &mut Visibility,
    )>,
    data: Res<Assets<SkeletonData>>,
    atlases: Res<Assets<Atlas>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut buffers: Local<Buffers>,
) {
    for (parent, pool) in &groups {
        let Ok((spine, handle, state)) = roots.get(parent.parent()) else {
            continue;
        };
        if !state.write {
            continue;
        }
        let atlas = data
            .get(&handle.0)
            .and_then(|d| atlases.get(&d.atlas_handle));
        for (index, entity) in pool.iter().enumerate() {
            let Ok((mut mesh, mut direct, mut aabb, mut visibility)) = children.get_mut(entity)
            else {
                continue;
            };
            let draw = spine
                .renderer
                .commands()
                .get(index)
                .filter(|d| state.has_renderable_geometry && !d.indices.is_empty());
            let draw = draw.and_then(|d| {
                let page = d.texture.0 as usize;
                let Some(atlas) = atlas else {
                    warn_once!("missing Spine atlas for ready skeleton");
                    return None;
                };
                let Some(Some(texture)) = atlas.images.get(page) else {
                    warn_once!(page, "unresolved Spine page");
                    return None;
                };
                Some((d, texture, atlas.atlas.pages[page].pma))
            });
            let Some((draw, texture, pma)) = draw else {
                visibility.set_if_neq(Visibility::Hidden);
                if !matches!(mesh.state, SpineMeshState::Empty) {
                    mesh.state = SpineMeshState::Empty;
                    if let Some(direct) = direct.as_mut() {
                        direct.clear();
                    }
                }
                continue;
            };
            buffers.fill(draw, pma);
            let vertices = draw.positions.as_chunks::<2>().0;
            let uvs = draw.uvs.as_chunks::<2>().0;
            if let Some(direct) = direct.as_mut() {
                if !direct.write(
                    entity,
                    vertices,
                    &buffers.indices,
                    uvs,
                    &buffers.colors,
                    &buffers.dark,
                ) {
                    *visibility = Visibility::Hidden;
                    continue;
                }
            } else if let Some(asset) = meshes.get_mut(&mesh.handle).as_deref_mut() {
                write_mesh_indices(asset, &buffers.indices);
                write_float32x2_attribute(
                    asset,
                    MeshVertexAttribute::new("Vertex_Position", 0, VertexFormat::Float32x2),
                    vertices,
                );
                write_zero_normals(asset, vertices.len());
                write_float32x2_attribute(asset, Mesh::ATTRIBUTE_UV_0, uvs);
                write_float32x4_attribute(asset, Mesh::ATTRIBUTE_COLOR, &buffers.colors);
                write_float32x4_attribute(asset, DARK_COLOR_ATTRIBUTE, &buffers.dark);
            } else {
                error!(?entity, "missing Spine mesh asset");
                *visibility = Visibility::Hidden;
                continue;
            }
            visibility.set_if_neq(Visibility::Inherited);
            mesh.state = SpineMeshState::Renderable {
                info: SpineMaterialInfo {
                    slot_index: draw.slots.first().copied().map(usize::from),
                    texture: texture.clone(),
                    blend_mode: draw.blend_mode,
                    premultiplied_alpha: pma,
                },
            };
            if let Some((l, r, b, t)) = draw.position_bounds() {
                write_spine_mesh_aabb(
                    &mut commands,
                    entity,
                    &mut aabb,
                    Aabb::from_min_max(Vec3::new(l, b, 0.), Vec3::new(r, t, 0.)),
                );
            }
        }
    }
}
