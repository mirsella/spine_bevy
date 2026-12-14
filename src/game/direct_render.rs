//! Stream command geometry through Bevy's existing Mesh2d material pass.

use std::{marker::PhantomData, ops::Range};

use bevy::{
    ecs::{
        change_detection::Tick,
        system::{SystemParamItem, lifetimeless::SRes},
    },
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
    render::{
        Extract, ExtractSchedule, GpuResourceAppExt, Render, RenderApp, RenderSystems,
        render_asset::RenderAssets,
        render_phase::{
            AddRenderCommand, DrawFunctions, PhaseItem, RenderCommand, RenderCommandResult,
            SetItemPipeline, TrackedRenderPass, ViewSortedRenderPhases,
        },
        render_resource::{BufferUsages, IndexFormat, RawBufferVec},
        renderer::{RenderDevice, RenderQueue},
        sync_world::{MainEntity, MainEntityHashMap},
    },
};
use bevy_sprite_render::{
    MATERIAL_2D_BIND_GROUP_INDEX, Material2d, PreparedMaterial2d, RenderMaterial2dInstances,
    RenderMesh2dInstances, SetMaterial2dBindGroup, SetMesh2dBindGroup, SetMesh2dViewBindGroup,
    SrgbTransparent2d,
};

use crate::materials::DARK_COLOR_ATTRIBUTE;

// Material2d specializes against this single indexed mesh. DrawGeometry
// supplies the actual vertices. Keep the fields in mesh attribute ID order.
pub(super) fn layout_mesh() -> Mesh {
    Mesh::new(PrimitiveTopology::TriangleList, default())
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.; 3]])
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.; 3]])
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0.; 2]])
        .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, vec![[0.; 4]])
        .with_inserted_attribute(DARK_COLOR_ATTRIBUTE, vec![[0.; 4]])
        .with_inserted_indices(Indices::U16(vec![0; 3]))
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct SpineDirectVertex {
    position: [f32; 3],
    normal: [f32; 3],
    uv: [f32; 2],
    color: [f32; 4],
    dark_color: [f32; 4],
}

/// CPU-side Spine geometry extracted to the render world for direct GPU upload.
#[derive(Component, Default)]
pub(crate) struct SpineDirectMesh {
    vertices: Vec<SpineDirectVertex>,
    indices: Vec<u16>,
}

impl SpineDirectMesh {
    pub(super) fn write(&mut self, draw: &spine_runtime::render::RenderCommand, pma: bool) {
        self.clear();
        self.indices.reserve(draw.indices.len());
        self.indices.extend(super::mesh::indices(draw));
        self.vertices.reserve(draw.num_vertices());
        let positions = draw.positions.as_chunks::<2>().0;
        let uvs = draw.uvs.as_chunks::<2>().0;
        for ((&[x, y], &uv), (color, dark_color)) in
            positions.iter().zip(uvs).zip(super::mesh::tints(draw, pma))
        {
            self.vertices.push(SpineDirectVertex {
                position: [x, y, 0.],
                normal: [0.; 3],
                uv,
                color,
                dark_color,
            });
        }
    }

    pub(crate) fn clear(&mut self) {
        self.vertices.clear();
        self.indices.clear();
    }
}

pub(crate) struct SpineDirectRenderPlugin;

impl Plugin for SpineDirectRenderPlugin {
    fn build(&self, app: &mut App) {
        if let Some(render) = app.get_sub_app_mut(RenderApp) {
            render
                .init_gpu_resource::<Geometry>()
                .add_systems(ExtractSchedule, extract)
                .add_systems(Render, upload.in_set(RenderSystems::PrepareResources));
        }
    }
}

/// Use streamed Spine geometry with the ordinary alpha-blended material `M`.
#[derive(Default)]
pub struct SpineDirectMaterial2dPlugin<M: Material2d>(PhantomData<M>);

impl<M: Material2d> Plugin for SpineDirectMaterial2dPlugin<M> {
    fn build(&self, app: &mut App) {
        if let Some(render) = app.get_sub_app_mut(RenderApp) {
            render
                .add_render_command::<SrgbTransparent2d, DirectDraw<M>>()
                .add_systems(
                    Render,
                    select_draw::<M>
                        .after(RenderSystems::Queue)
                        .before(RenderSystems::PhaseSort),
                );
        }
    }
}

#[derive(Resource)]
struct Geometry {
    vertices: RawBufferVec<SpineDirectVertex>,
    indices: RawBufferVec<u32>,
    ranges: MainEntityHashMap<(Tick, Range<u32>)>,
}

impl Default for Geometry {
    fn default() -> Self {
        Self {
            vertices: RawBufferVec::new(BufferUsages::VERTEX),
            indices: RawBufferVec::new(BufferUsages::INDEX),
            ranges: default(),
        }
    }
}

fn extract(
    meshes: Extract<Query<(Entity, Ref<SpineDirectMesh>, &ViewVisibility)>>,
    mut geometry: ResMut<Geometry>,
) {
    // Compare main-world ticks to the last upload. Transform and material
    // changes alone don't require re-packing a paused or retained scene.
    let visible = || {
        meshes
            .iter()
            .filter(|(_, mesh, vis)| vis.get() && !mesh.indices.is_empty())
    };
    let mut count = 0;
    if visible().all(|(id, mesh, _)| {
        count += 1;
        geometry
            .ranges
            .get(&MainEntity::from(id))
            .is_some_and(|(tick, _)| *tick == mesh.last_changed())
    }) && count == geometry.ranges.len()
    {
        return;
    }
    let geometry = &mut *geometry;
    geometry.vertices.clear();
    geometry.indices.clear();
    geometry.ranges.clear();
    for (id, mesh, _) in visible() {
        let base = geometry.vertices.len() as u32;
        let start = geometry.indices.len() as u32;
        geometry
            .vertices
            .values_mut()
            .extend_from_slice(&mesh.vertices);
        geometry
            .indices
            .extend(mesh.indices.iter().map(|&i| base + u32::from(i)));
        geometry.ranges.insert(
            id.into(),
            (mesh.last_changed(), start..geometry.indices.len() as u32),
        );
    }
}

fn upload(mut geometry: ResMut<Geometry>, device: Res<RenderDevice>, queue: Res<RenderQueue>) {
    if geometry.is_changed() && !geometry.ranges.is_empty() {
        let geometry = geometry.bypass_change_detection();
        geometry.vertices.write_buffer(&device, &queue);
        geometry.indices.write_buffer(&device, &queue);
    }
}

// Keep Bevy's retained sRGB phase entry, material bindings and pipeline.
// A transform alone doesn't requeue a mesh, so refresh its depth as well.
fn select_draw<M: Material2d>(
    geometry: Res<Geometry>,
    functions: Res<DrawFunctions<SrgbTransparent2d>>,
    instances: Res<RenderMesh2dInstances>,
    materials: Res<RenderMaterial2dInstances<M>>,
    prepared: Res<RenderAssets<PreparedMaterial2d<M>>>,
    mut phases: ResMut<ViewSortedRenderPhases<SrgbTransparent2d>>,
) {
    if materials.is_empty() || geometry.ranges.is_empty() {
        return;
    }
    let draw = functions.read().id::<DirectDraw<M>>();
    for (&id, &handle) in materials.iter() {
        if !geometry.ranges.contains_key(&id) {
            continue;
        }
        let (Some(instance), Some(material)) = (instances.get(&id), prepared.get(handle)) else {
            continue;
        };
        let depth =
            instance.transforms.world_from_local.translation.z + material.properties.depth_bias;
        for phase in phases.values_mut() {
            if let Some(item) = phase.items.get_mut(&(Entity::PLACEHOLDER, id)) {
                item.draw_function = draw;
                item.sort_key.0 = depth;
            }
        }
    }
}

type DirectDraw<M> = (
    SetItemPipeline,
    SetMesh2dViewBindGroup<0>,
    SetMesh2dBindGroup<1>,
    SetMaterial2dBindGroup<M, MATERIAL_2D_BIND_GROUP_INDEX>,
    DrawGeometry,
);

struct DrawGeometry;

impl RenderCommand<SrgbTransparent2d> for DrawGeometry {
    type Param = SRes<Geometry>;
    type ViewQuery = ();
    type ItemQuery = ();

    fn render<'w>(
        item: &SrgbTransparent2d,
        _: (),
        _: Option<()>,
        geometry: SystemParamItem<'w, '_, Self::Param>,
        pass: &mut TrackedRenderPass<'w>,
    ) -> RenderCommandResult {
        let geometry = geometry.into_inner();
        let (Some((_, range)), Some(vertices), Some(indices)) = (
            geometry.ranges.get(&item.main_entity()),
            geometry.vertices.buffer(),
            geometry.indices.buffer(),
        ) else {
            return RenderCommandResult::Skip;
        };
        pass.set_vertex_buffer(0, vertices.slice(..));
        pass.set_index_buffer(indices.slice(..), IndexFormat::Uint32);
        pass.draw_indexed(range.clone(), 0, item.batch_range.clone());
        RenderCommandResult::Success
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{ecs::schedule::ScheduleLabel, render::extract_plugin::ExtractPlugin};

    #[test]
    fn extraction_rebases_indices_after_hiding_and_revealing_a_mesh() {
        let mut app = App::new();
        app.add_plugins(ExtractPlugin::default());
        let render = app.get_sub_app_mut(RenderApp).unwrap();
        render
            .init_resource::<Geometry>()
            .add_systems(ExtractSchedule, extract);
        render.update_schedule = Some(Render.intern());
        let source = || SpineDirectMesh {
            vertices: vec![bytemuck::Zeroable::zeroed(); 3],
            indices: vec![0, 2, 1],
        };
        let entity = app
            .world_mut()
            .spawn((source(), ViewVisibility::VISIBLE))
            .id();
        app.world_mut().spawn((source(), ViewVisibility::VISIBLE));
        for (visibility, expected) in [(true, 2), (false, 1), (true, 2)] {
            *app.world_mut().get_mut::<ViewVisibility>(entity).unwrap() = if visibility {
                ViewVisibility::VISIBLE
            } else {
                ViewVisibility::HIDDEN
            };
            app.update();
            let geometry = app
                .get_sub_app(RenderApp)
                .unwrap()
                .world()
                .resource::<Geometry>();
            assert_eq!(geometry.ranges.len(), expected);
            assert_eq!(
                geometry.ranges.contains_key(&MainEntity::from(entity)),
                visibility
            );
            assert_eq!(
                geometry.indices.values(),
                &[0, 2, 1, 3, 5, 4][..expected * 3]
            );
        }
    }
}
