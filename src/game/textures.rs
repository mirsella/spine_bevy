//! Events and lifecycle state for textures referenced by Spine atlases.

use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    fmt,
    path::Path,
    sync::Arc,
};

use bevy::{
    asset::{AssetEvent, AssetLoadError, AssetPath, UntypedAssetId},
    image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor},
    prelude::*,
    render::render_resource::{TextureDimension, TextureFormat},
};
use spine_runtime::atlas::{TextureFilter, TextureWrap};

use crate::Atlas;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpineTexturePageStatus {
    Loading,
    Loaded,
    Failed,
}

/// Readiness of every image referenced by a Spine atlas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpineAtlasStatus {
    Loading,
    Loaded,
    /// A page failed an invariant check or the application reported a terminal load failure.
    Failed,
}

type SpineTexturePathResolverFn = dyn Fn(&str, bool) -> String + Send + Sync;

/// Resolves the logical page path written in an atlas to the path that should be loaded.
///
/// The callback receives the page's premultiplied-alpha flag so applications can select a
/// compressed variant for ordinary pages and the canonical PNG for PMA pages.
#[derive(Resource, Clone)]
pub struct SpineTexturePathResolver {
    resolver: Arc<SpineTexturePathResolverFn>,
}

impl fmt::Debug for SpineTexturePathResolver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SpineTexturePathResolver")
            .finish_non_exhaustive()
    }
}

impl SpineTexturePathResolver {
    pub fn new(resolver: impl Fn(&str, bool) -> String + Send + Sync + 'static) -> Self {
        Self {
            resolver: Arc::new(resolver),
        }
    }

    pub fn resolve(&self, logical_path: &str, premultiplied_alpha: bool) -> String {
        (self.resolver)(logical_path, premultiplied_alpha)
    }
}

impl Default for SpineTexturePathResolver {
    fn default() -> Self {
        Self::new(|path, _| path.to_owned())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SpineTextureConfig {
    premultiplied_alpha: bool,
    min_filter: TextureFilter,
    mag_filter: TextureFilter,
    u_wrap: TextureWrap,
    v_wrap: TextureWrap,
}

/// A terminal asset load failure selected by the application's retry policy.
///
/// Ordinary [`bevy::asset::AssetLoadFailedEvent`] messages are intentionally not terminal: the application may
/// retry the same path and a later asset event will make the page ready.
#[derive(Debug, Clone, Message)]
pub struct SpineAssetLoadFailedEvent {
    pub id: UntypedAssetId,
    pub path: AssetPath<'static>,
    pub error: AssetLoadError,
}

#[derive(Resource, Default)]
pub(crate) struct SpineTextures {
    pages: HashMap<SpinePageKey, SpinePageState>,
    pages_by_image: HashMap<AssetId<Image>, HashSet<SpinePageKey>>,
    atlases: HashMap<AssetId<Atlas>, SpineAtlasState>,
    pma_prepared: HashMap<AssetId<Image>, ImageContentIdentity>,
    // Path-keyed so a later SkeletonData/page generation observes an earlier terminal event.
    terminal_failures: HashSet<AssetPath<'static>>,
    revision: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct SpinePageKey {
    atlas: AssetId<Atlas>,
    index: usize,
}

#[derive(Debug, Default)]
struct SpineAtlasState {
    live_pages: usize,
    pending_pages: usize,
    failed_pages: usize,
}

#[derive(Debug)]
struct SpinePageState {
    image: Option<AssetId<Image>>,
    path: Option<AssetPath<'static>>,
    config: SpineTextureConfig,
    status: SpineTexturePageStatus,
    terminal_failure: bool,
}

// A Modified event may only change the sampler. Track image content identity
// to avoid applying PMA twice without hashing the entire texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ImageContentIdentity {
    data_pointer: usize,
    data_length: usize,
    data_capacity: usize,
    format: TextureFormat,
    dimension: TextureDimension,
    width: u32,
    height: u32,
    depth_or_array_layers: u32,
    mip_level_count: u32,
    sample_count: u32,
}

impl SpineAtlasState {
    fn status(&self) -> SpineAtlasStatus {
        if self.failed_pages != 0 {
            SpineAtlasStatus::Failed
        } else if self.live_pages != 0 && self.pending_pages == 0 {
            SpineAtlasStatus::Loaded
        } else {
            SpineAtlasStatus::Loading
        }
    }
}

impl SpineTextures {
    pub(crate) fn update(
        &mut self,
        asset_server: &AssetServer,
        atlases: &mut Assets<Atlas>,
        images: &mut Assets<Image>,
        path_resolver: &SpineTexturePathResolver,
        changed_atlases: &HashSet<AssetId<Atlas>>,
        removed_atlases: &HashSet<AssetId<Atlas>>,
    ) -> u64 {
        let mut created_images = HashSet::new();

        for atlas_id in removed_atlases {
            unregister_atlas(self, *atlas_id);
        }
        for atlas_id in changed_atlases {
            sync_atlas(
                self,
                *atlas_id,
                atlases,
                asset_server,
                path_resolver,
                &mut created_images,
            );
        }
        prune_terminal_failures(self, asset_server);

        for image_id in created_images {
            prepare_image(self, image_id, images, false);
        }
        self.revision
    }

    pub(crate) fn atlas_status(&self, atlas: &Handle<Atlas>) -> Option<SpineAtlasStatus> {
        self.atlases.get(&atlas.id()).map(SpineAtlasState::status)
    }

    fn pages_for_path(&self, path: &AssetPath<'_>) -> Vec<SpinePageKey> {
        self.pages
            .iter()
            .filter_map(|(page_id, page)| (page.path.as_ref() == Some(path)).then_some(*page_id))
            .collect()
    }

    /// Retains a terminal failure even when no page currently uses the path.
    pub(crate) fn record_terminal_failure(&mut self, path: &AssetPath<'_>) {
        let path = path.clone_owned();
        self.terminal_failures.insert(path.clone());
        let page_ids = self.pages_for_path(&path);
        for page_id in &page_ids {
            mark_page_terminal_failure(self, page_id);
        }
    }

    pub(crate) fn has_terminal_failure(&self, path: &AssetPath<'_>) -> bool {
        self.terminal_failures.contains(path)
    }

    pub(crate) fn atlas_uses_path(&self, atlas: &Handle<Atlas>, path: &AssetPath<'_>) -> bool {
        self.pages.iter().any(|(page_id, page)| {
            page_id.atlas == atlas.id()
                && page
                    .path
                    .as_ref()
                    .is_some_and(|page_path| page_path == path)
        })
    }

    /// Clears a retained failure after a successful asset generation.
    pub(crate) fn clear_terminal_failure(&mut self, path: &AssetPath<'static>) {
        if !self.terminal_failures.remove(path) {
            return;
        }
        for page_id in self.pages_for_path(path) {
            if let Some(page) = self.pages.get_mut(&page_id) {
                page.terminal_failure = false;
            }
            set_page_status(self, &page_id, SpineTexturePageStatus::Loading);
        }
    }

    pub(crate) fn clear_successfully_loaded(
        &mut self,
        asset_server: &AssetServer,
    ) -> Vec<AssetPath<'static>> {
        let paths: Vec<_> = self
            .terminal_failures
            .iter()
            .filter(|path| {
                asset_server
                    .get_path_ids((*path).clone())
                    .into_iter()
                    .any(|id| asset_server.is_loaded_with_dependencies(id))
            })
            .cloned()
            .collect();
        for path in &paths {
            self.clear_terminal_failure(path);
        }
        paths
    }
}

fn sync_atlas(
    data: &mut SpineTextures,
    atlas_id: AssetId<Atlas>,
    atlases: &mut Assets<Atlas>,
    asset_server: &AssetServer,
    path_resolver: &SpineTexturePathResolver,
    created_images: &mut HashSet<AssetId<Image>>,
) {
    let Some(atlas) = atlases.get_mut_untracked(atlas_id) else {
        unregister_atlas(data, atlas_id);
        return;
    };
    // Page IDs in render commands are indices into this exact atlas. Only a
    // shrinking atlas can retire an index; replacing a page rebinds its image.
    let previous_count = data
        .atlases
        .get(&atlas_id)
        .map_or(0, |state| state.live_pages);
    for index in atlas.atlas.pages.len()..previous_count {
        unregister_page(
            data,
            &SpinePageKey {
                atlas: atlas_id,
                index,
            },
        );
    }
    for (index, page) in atlas.atlas.pages.iter().enumerate() {
        let key = SpinePageKey {
            atlas: atlas_id,
            index,
        };
        let config = SpineTextureConfig {
            premultiplied_alpha: page.pma,
            min_filter: page.min_filter,
            mag_filter: page.mag_filter,
            u_wrap: page.u_wrap,
            v_wrap: page.v_wrap,
        };
        register_page(data, key, config);
        let resolved = path_resolver.resolve(&page.name, page.pma);
        if page.pma
            && Path::new(&resolved)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("ktx2"))
        {
            error!(path = %resolved, "PMA Spine atlas page resolved to compressed data");
            mark_page_terminal_failure(data, &key);
            continue;
        }
        let path = AssetPath::parse(&resolved).into_owned();
        set_page_path(data, &key, path.clone());
        let handle: Handle<Image> = asset_server.load(path);
        set_page_image(data, &key, handle.id());
        created_images.insert(handle.id());
        atlas.images[index] = Some(handle);
    }
}

fn register_page(data: &mut SpineTextures, page_id: SpinePageKey, config: SpineTextureConfig) {
    let (new_page, config_changed, terminal_failure) = match data.pages.entry(page_id) {
        Entry::Vacant(entry) => {
            entry.insert(SpinePageState {
                image: None,
                path: None,
                config,
                status: SpineTexturePageStatus::Loading,
                terminal_failure: false,
            });
            (true, false, false)
        }
        Entry::Occupied(mut entry) => {
            let page = entry.get_mut();
            let config_changed = page.config != config;
            page.config = config;
            (false, config_changed, page.terminal_failure)
        }
    };
    if new_page {
        let atlas = data.atlases.entry(page_id.atlas).or_default();
        atlas.live_pages += 1;
        atlas.pending_pages += 1;
        data.revision = data.revision.wrapping_add(1);
    } else if config_changed && !terminal_failure {
        set_page_status(data, &page_id, SpineTexturePageStatus::Loading);
    }
}

fn set_page_status(
    data: &mut SpineTextures,
    page_id: &SpinePageKey,
    status: SpineTexturePageStatus,
) -> bool {
    let Some(page) = data.pages.get_mut(page_id) else {
        return false;
    };
    let previous = page.status;
    if previous == status {
        return true;
    }
    let Some(atlas) = data.atlases.get_mut(&page_id.atlas) else {
        error!(atlas = ?page_id.atlas, "Spine page has no atlas readiness state");
        return false;
    };
    match previous {
        SpineTexturePageStatus::Loading => atlas.pending_pages -= 1,
        SpineTexturePageStatus::Failed => atlas.failed_pages -= 1,
        SpineTexturePageStatus::Loaded => {}
    }
    match status {
        SpineTexturePageStatus::Loading => atlas.pending_pages += 1,
        SpineTexturePageStatus::Failed => atlas.failed_pages += 1,
        SpineTexturePageStatus::Loaded => {}
    }
    page.status = status;
    data.revision = data.revision.wrapping_add(1);
    true
}

fn unregister_atlas(data: &mut SpineTextures, atlas_id: AssetId<Atlas>) {
    let Some(atlas) = data.atlases.get(&atlas_id) else {
        return;
    };
    for index in 0..atlas.live_pages {
        unregister_page(
            data,
            &SpinePageKey {
                atlas: atlas_id,
                index,
            },
        );
    }
}

fn unregister_page(data: &mut SpineTextures, page_id: &SpinePageKey) {
    let Some(page) = data.pages.remove(page_id) else {
        return;
    };
    if let Some(atlas) = data.atlases.get_mut(&page_id.atlas) {
        match page.status {
            SpineTexturePageStatus::Loading => atlas.pending_pages -= 1,
            SpineTexturePageStatus::Failed => atlas.failed_pages -= 1,
            SpineTexturePageStatus::Loaded => {}
        }
        atlas.live_pages -= 1;
        if atlas.live_pages == 0 {
            data.atlases.remove(&page_id.atlas);
        }
    }
    if let Some(image_id) = page.image {
        remove_image_page(data, image_id, page_id);
    }
    data.revision = data.revision.wrapping_add(1);
}

fn set_page_image(data: &mut SpineTextures, key: &SpinePageKey, image: AssetId<Image>) {
    let page = data
        .pages
        .get_mut(key)
        .expect("register the atlas page before binding its image");
    let previous = page.image.replace(image);
    if previous == Some(image) {
        return;
    }
    let failed = page.terminal_failure;
    if let Some(previous) = previous {
        remove_image_page(data, previous, key);
    }
    data.pages_by_image.entry(image).or_default().insert(*key);
    if !failed {
        set_page_status(data, key, SpineTexturePageStatus::Loading);
    }
}

fn set_page_path(data: &mut SpineTextures, key: &SpinePageKey, path: AssetPath<'static>) {
    let page = data
        .pages
        .get_mut(key)
        .expect("register the atlas page before binding its path");
    if page.path.as_ref() == Some(&path) {
        return;
    }
    page.terminal_failure = data.terminal_failures.contains(&path);
    page.path = Some(path);
    let status = if page.terminal_failure {
        SpineTexturePageStatus::Failed
    } else {
        SpineTexturePageStatus::Loading
    };
    set_page_status(data, key, status);
}

fn pages_for_image(data: &SpineTextures, image: AssetId<Image>) -> Vec<SpinePageKey> {
    data.pages_by_image
        .get(&image)
        .into_iter()
        .flatten()
        .cloned()
        .collect()
}

fn remove_image_page(data: &mut SpineTextures, image: AssetId<Image>, page_id: &SpinePageKey) {
    let Some(pages) = data.pages_by_image.get_mut(&image) else {
        error!(?image, ?page_id, "Spine image index is missing a live page");
        return;
    };
    pages.remove(page_id);
    if pages.is_empty() {
        data.pages_by_image.remove(&image);
        data.pma_prepared.remove(&image);
    }
}

fn fail_pages(data: &mut SpineTextures, page_ids: &[SpinePageKey], reason: &str) {
    error!(%reason, "Spine atlas page preparation failed terminally");
    for page_id in page_ids {
        mark_page_terminal_failure(data, page_id);
    }
}

fn mark_page_terminal_failure(data: &mut SpineTextures, page_id: &SpinePageKey) {
    set_page_status(data, page_id, SpineTexturePageStatus::Failed);
    if let Some(page) = data.pages.get_mut(page_id) {
        page.terminal_failure = true;
    }
}

fn prune_terminal_failures(data: &mut SpineTextures, asset_server: &AssetServer) {
    let stale_paths: Vec<_> = data
        .terminal_failures
        .iter()
        .filter(|path| {
            !data
                .pages
                .values()
                .any(|page| page.path.as_ref() == Some(*path))
                && asset_server.get_path_ids((*path).clone()).is_empty()
        })
        .cloned()
        .collect();
    for path in stale_paths {
        trace!(%path, "discarding terminal Spine asset failure after its assets left scope");
        data.terminal_failures.remove(&path);
    }
}

/// Adjusts Spine samplers and PMA pixels after the corresponding image asset is available.
///
/// This is event-driven by image asset changes. It never scans the world or reprocesses every live
/// image every frame.
pub(crate) fn adjust_spine_textures(
    mut image_events: MessageReader<AssetEvent<Image>>,
    mut images: ResMut<Assets<Image>>,
    mut spine_textures: ResMut<SpineTextures>,
) {
    let mut new_generations = HashSet::new();
    let mut loaded_events = HashSet::new();
    for event in image_events.read() {
        match event {
            AssetEvent::Added { id } | AssetEvent::Modified { id } => {
                new_generations.insert(*id);
                loaded_events.remove(id);
            }
            AssetEvent::LoadedWithDependencies { id } => {
                loaded_events.insert(*id);
            }
            AssetEvent::Removed { id } => {
                spine_textures.remove_image(*id);
                new_generations.remove(id);
                loaded_events.remove(id);
            }
            AssetEvent::Unused { id } => {
                if spine_textures.has_image(*id) {
                    error!(id = ?id, "Spine page image became unused while its page was live");
                }
            }
        }
    }

    for image_id in new_generations {
        prepare_image(&mut spine_textures, image_id, &mut images, true);
    }
    for image_id in loaded_events {
        prepare_image(&mut spine_textures, image_id, &mut images, false);
    }
}

impl SpineTextures {
    fn remove_image(&mut self, image_id: AssetId<Image>) {
        self.pma_prepared.remove(&image_id);
        for page_id in pages_for_image(self, image_id) {
            let Some(terminal_failure) = self.pages.get(&page_id).map(|page| page.terminal_failure)
            else {
                continue;
            };
            if !terminal_failure {
                set_page_status(self, &page_id, SpineTexturePageStatus::Loading);
            }
        }
    }

    fn has_image(&self, image_id: AssetId<Image>) -> bool {
        self.pages_by_image.contains_key(&image_id)
    }
}

fn prepare_image(
    data: &mut SpineTextures,
    image_id: AssetId<Image>,
    images: &mut Assets<Image>,
    new_generation: bool,
) {
    let page_ids = pages_for_image(data, image_id);
    if page_ids.is_empty() {
        return;
    }

    let content_identity = images.get(image_id).map(image_content_identity);
    let pma_already_prepared = content_identity
        .is_some_and(|identity| data.pma_prepared.get(&image_id) == Some(&identity));
    if new_generation && !pma_already_prepared {
        data.pma_prepared.remove(&image_id);
        for page_id in &page_ids {
            let Some(terminal_failure) = data.pages.get(page_id).map(|page| page.terminal_failure)
            else {
                continue;
            };
            if !terminal_failure {
                set_page_status(data, page_id, SpineTexturePageStatus::Loading);
            }
        }
    }

    let mut config = None;
    for page_id in &page_ids {
        let Some(page) = data.pages.get(page_id) else {
            continue;
        };
        if page.terminal_failure {
            return;
        }
        if let Some(previous) = config {
            if !same_sampling(previous, page.config) {
                fail_pages(
                    data,
                    &page_ids,
                    "Spine atlas pages sharing one image use different sampler settings",
                );
                return;
            }
            if previous.premultiplied_alpha != page.config.premultiplied_alpha {
                fail_pages(
                    data,
                    &page_ids,
                    "Spine atlas pages sharing one image disagree on premultiplied alpha",
                );
                return;
            }
        } else {
            config = Some(page.config);
        }
    }
    let Some(config) = config else {
        return;
    };
    if page_ids.iter().all(|id| {
        data.pages
            .get(id)
            .is_some_and(|page| page.status == SpineTexturePageStatus::Loaded)
    }) {
        return;
    }

    let Some(image) = images.get_mut_untracked(image_id) else {
        // A failed load is deliberately left Loading. The application's retry policy owns the
        // next attempt and its Added/Modified event will call this function again.
        return;
    };
    let Some(sampler) = sampler_for(config) else {
        fail_pages(data, &page_ids, "invalid Spine atlas sampler settings");
        return;
    };
    image.sampler = sampler;
    if config.premultiplied_alpha
        && !pma_already_prepared
        && let Err(error) = prepare_pma(image)
    {
        fail_pages(
            data,
            &page_ids,
            &format!("invalid premultiplied Spine atlas image: {error:?}"),
        );
        return;
    }
    if config.premultiplied_alpha {
        let Some(content_identity) = content_identity else {
            fail_pages(
                data,
                &page_ids,
                "Spine atlas image content disappeared during PMA preparation",
            );
            return;
        };
        data.pma_prepared.insert(image_id, content_identity);
    }

    for page_id in page_ids {
        set_page_status(data, &page_id, SpineTexturePageStatus::Loaded);
    }
}

fn image_content_identity(image: &Image) -> ImageContentIdentity {
    let (data_pointer, data_length, data_capacity) = image
        .data
        .as_ref()
        .map(|data| (data.as_ptr() as usize, data.len(), data.capacity()))
        .unwrap_or_default();
    let descriptor = &image.texture_descriptor;
    ImageContentIdentity {
        data_pointer,
        data_length,
        data_capacity,
        format: descriptor.format,
        dimension: descriptor.dimension,
        width: descriptor.size.width,
        height: descriptor.size.height,
        depth_or_array_layers: descriptor.size.depth_or_array_layers,
        mip_level_count: descriptor.mip_level_count,
        sample_count: descriptor.sample_count,
    }
}

fn same_sampling(left: SpineTextureConfig, right: SpineTextureConfig) -> bool {
    left.min_filter == right.min_filter
        && left.mag_filter == right.mag_filter
        && left.u_wrap == right.u_wrap
        && left.v_wrap == right.v_wrap
}

fn sampler_for(config: SpineTextureConfig) -> Option<ImageSampler> {
    Some(ImageSampler::Descriptor(ImageSamplerDescriptor {
        min_filter: filter_for(config.min_filter)?,
        mag_filter: filter_for(config.mag_filter)?,
        address_mode_u: wrap_for(config.u_wrap),
        address_mode_v: wrap_for(config.v_wrap),
        ..Default::default()
    }))
}

fn filter_for(filter: TextureFilter) -> Option<ImageFilterMode> {
    match filter {
        TextureFilter::Unknown => None,
        TextureFilter::Nearest => Some(ImageFilterMode::Nearest),
        TextureFilter::Linear
        | TextureFilter::MipMap
        | TextureFilter::MipMapNearestNearest
        | TextureFilter::MipMapLinearNearest
        | TextureFilter::MipMapNearestLinear
        | TextureFilter::MipMapLinearLinear => Some(ImageFilterMode::Linear),
    }
}

fn wrap_for(wrap: TextureWrap) -> ImageAddressMode {
    match wrap {
        TextureWrap::MirroredRepeat => ImageAddressMode::MirrorRepeat,
        TextureWrap::ClampToEdge => ImageAddressMode::ClampToEdge,
        TextureWrap::Repeat => ImageAddressMode::Repeat,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PmaError {
    Compressed,
    WrongFormat,
    WrongDimensions,
    MissingCpuData,
    WrongDataLength,
}

fn prepare_pma(image: &mut Image) -> Result<(), PmaError> {
    if image.is_compressed() {
        return Err(PmaError::Compressed);
    }
    if image.texture_descriptor.format != TextureFormat::Rgba8UnormSrgb {
        return Err(PmaError::WrongFormat);
    }
    let size = image.texture_descriptor.size;
    if image.texture_descriptor.dimension != TextureDimension::D2
        || size.width == 0
        || size.height == 0
        || size.depth_or_array_layers != 1
        || image.texture_descriptor.mip_level_count != 1
        || image.texture_descriptor.sample_count != 1
    {
        return Err(PmaError::WrongDimensions);
    }
    let Some(expected_len) = (size.width as usize)
        .checked_mul(size.height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
    else {
        return Err(PmaError::WrongDataLength);
    };
    let Some(data) = image.data.as_mut() else {
        return Err(PmaError::MissingCpuData);
    };
    if data.len() != expected_len {
        return Err(PmaError::WrongDataLength);
    }

    for [red, green, blue, alpha] in data.as_chunks_mut::<4>().0 {
        let mut rgba = Srgba::rgba_u8(*red, *green, *blue, *alpha);
        if rgba.alpha != 0. {
            rgba = Srgba::new(
                rgba.red / rgba.alpha,
                rgba.green / rgba.alpha,
                rgba.blue / rgba.alpha,
                rgba.alpha,
            );
        } else {
            rgba = Srgba::new(0., 0., 0., 0.);
        }
        let mut linear = LinearRgba::from(rgba);
        linear.red *= linear.alpha;
        linear.green *= linear.alpha;
        linear.blue *= linear.alpha;
        rgba = Srgba::from(linear);
        *red = (rgba.red * 255.) as u8;
        *green = (rgba.green * 255.) as u8;
        *blue = (rgba.blue * 255.) as u8;
        *alpha = (rgba.alpha * 255.) as u8;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_page(atlas: AssetId<Atlas>, index: usize) -> SpinePageKey {
        SpinePageKey { atlas, index }
    }

    fn test_config() -> SpineTextureConfig {
        SpineTextureConfig {
            premultiplied_alpha: false,
            min_filter: TextureFilter::Linear,
            mag_filter: TextureFilter::Linear,
            u_wrap: TextureWrap::ClampToEdge,
            v_wrap: TextureWrap::ClampToEdge,
        }
    }

    fn pma_config() -> SpineTextureConfig {
        SpineTextureConfig {
            premultiplied_alpha: true,
            ..test_config()
        }
    }

    #[test]
    fn resolver_is_pma_aware() {
        let resolver = SpineTexturePathResolver::new(|path, pma| {
            if pma {
                path.to_owned()
            } else {
                format!("bc7/{path}").replace(".png", ".ktx2")
            }
        });
        for (pma, expected) in [
            (true, "cards/castle/castle.png"),
            (false, "bc7/cards/castle/castle.ktx2"),
        ] {
            assert_eq!(resolver.resolve("cards/castle/castle.png", pma), expected);
        }
    }

    #[test]
    fn pma_validation_rejects_invalid_inputs_without_mutation() {
        let cases = [
            (TextureFormat::Bc7RgbaUnormSrgb, None, PmaError::Compressed),
            (TextureFormat::Rgba8Unorm, None, PmaError::WrongFormat),
        ];
        for (format, data, expected) in cases {
            let mut image = Image::default();
            image.texture_descriptor.format = format;
            image.data = data;
            assert_eq!(prepare_pma(&mut image), Err(expected));
        }

        let mut image = Image {
            data: Some(vec![1, 2, 3]),
            ..default()
        };
        let original = image.data.clone();
        assert_eq!(prepare_pma(&mut image), Err(PmaError::WrongDataLength));
        assert_eq!(image.data, original);
    }

    #[test]
    fn atlas_status_tracks_all_live_pages() {
        let mut textures = SpineTextures::default();
        let atlas: Handle<Atlas> =
            bevy::asset::uuid_handle!("f3bb4f7f-a4df-4ed8-9c8e-64f5cce0c0b1");
        let page1 = test_page(atlas.id(), 1);
        let page2 = test_page(atlas.id(), 2);
        register_page(&mut textures, page1, test_config());
        register_page(&mut textures, page2, test_config());
        for (page_id, page_status, expected) in [
            (
                page1,
                SpineTexturePageStatus::Loading,
                SpineAtlasStatus::Loading,
            ),
            (
                page2,
                SpineTexturePageStatus::Loading,
                SpineAtlasStatus::Loading,
            ),
            (
                page1,
                SpineTexturePageStatus::Loaded,
                SpineAtlasStatus::Loading,
            ),
            (
                page2,
                SpineTexturePageStatus::Loaded,
                SpineAtlasStatus::Loaded,
            ),
            (
                page2,
                SpineTexturePageStatus::Loading,
                SpineAtlasStatus::Loading,
            ),
            (
                page2,
                SpineTexturePageStatus::Loaded,
                SpineAtlasStatus::Loaded,
            ),
            (
                page2,
                SpineTexturePageStatus::Failed,
                SpineAtlasStatus::Failed,
            ),
        ] {
            assert!(set_page_status(&mut textures, &page_id, page_status));
            assert_eq!(textures.atlas_status(&atlas), Some(expected));
        }
        unregister_page(&mut textures, &page1);
        assert_eq!(
            textures.atlas_status(&atlas),
            Some(SpineAtlasStatus::Failed)
        );
    }

    #[test]
    fn missing_image_stays_loading_until_a_later_asset_event() {
        let atlas: Handle<Atlas> =
            bevy::asset::uuid_handle!("f3bb4f7f-a4df-4ed8-9c8e-64f5cce0c0b2");
        let image: Handle<Image> =
            bevy::asset::uuid_handle!("f3bb4f7f-a4df-4ed8-9c8e-64f5cce0c0b3");
        let mut textures = SpineTextures::default();
        let page = test_page(atlas.id(), 7);
        register_page(&mut textures, page, test_config());
        set_page_image(&mut textures, &page, image.id());
        let mut images = Assets::default();
        prepare_image(&mut textures, image.id(), &mut images, false);
        assert_eq!(
            textures.atlas_status(&atlas),
            Some(SpineAtlasStatus::Loading)
        );

        images.insert(image.id(), Image::default()).unwrap();
        prepare_image(&mut textures, image.id(), &mut images, false);
        assert_eq!(
            textures.atlas_status(&atlas),
            Some(SpineAtlasStatus::Loaded)
        );
    }

    #[test]
    fn terminal_failure_before_page_registration_survives_page_recreation() {
        let atlas: Handle<Atlas> =
            bevy::asset::uuid_handle!("f3bb4f7f-a4df-4ed8-9c8e-64f5cce0c0b8");
        let path = AssetPath::parse("chests/chest.png");
        let mut textures = SpineTextures::default();

        textures.record_terminal_failure(&path);
        for index in [1, 2] {
            let page = test_page(atlas.id(), index);
            register_page(&mut textures, page, test_config());
            set_page_path(&mut textures, &page, path.clone_owned());
            assert_eq!(
                textures.atlas_status(&atlas),
                Some(SpineAtlasStatus::Failed)
            );
            unregister_page(&mut textures, &page);
        }

        textures.clear_terminal_failure(&path);
        assert!(!textures.has_terminal_failure(&path));
    }

    #[test]
    fn shared_image_conflicts_fail_every_page() {
        for conflicting_config in [
            pma_config(),
            SpineTextureConfig {
                min_filter: TextureFilter::Nearest,
                ..test_config()
            },
        ] {
            let atlas: Handle<Atlas> =
                bevy::asset::uuid_handle!("f3bb4f7f-a4df-4ed8-9c8e-64f5cce0c0b4");
            let image: Handle<Image> =
                bevy::asset::uuid_handle!("f3bb4f7f-a4df-4ed8-9c8e-64f5cce0c0b5");
            let mut textures = SpineTextures::default();
            let page1 = test_page(atlas.id(), 1);
            let page2 = test_page(atlas.id(), 2);
            register_page(&mut textures, page1, test_config());
            register_page(&mut textures, page2, conflicting_config);
            set_page_image(&mut textures, &page1, image.id());
            set_page_image(&mut textures, &page2, image.id());

            let mut images = Assets::default();
            images.insert(image.id(), Image::default()).unwrap();
            prepare_image(&mut textures, image.id(), &mut images, false);

            assert_eq!(
                textures.atlas_status(&atlas),
                Some(SpineAtlasStatus::Failed)
            );
        }
    }

    #[test]
    fn pma_is_applied_once_per_image_generation() {
        let atlas: Handle<Atlas> =
            bevy::asset::uuid_handle!("f3bb4f7f-a4df-4ed8-9c8e-64f5cce0c0b6");
        let image: Handle<Image> =
            bevy::asset::uuid_handle!("f3bb4f7f-a4df-4ed8-9c8e-64f5cce0c0b7");
        let mut textures = SpineTextures::default();
        let page1 = test_page(atlas.id(), 1);
        let page2 = test_page(atlas.id(), 2);
        register_page(&mut textures, page1, pma_config());
        set_page_image(&mut textures, &page1, image.id());

        let raw = vec![128, 64, 32, 128];
        let mut images = Assets::default();
        images
            .insert(
                image.id(),
                Image {
                    data: Some(raw.clone()),
                    ..default()
                },
            )
            .unwrap();
        prepare_image(&mut textures, image.id(), &mut images, false);
        let prepared = images.get(image.id()).unwrap().data.clone();

        // Simulate an external sampler-only mutation emitting Modified without replacing pixels.
        prepare_image(&mut textures, image.id(), &mut images, true);
        assert_eq!(images.get(image.id()).unwrap().data, prepared);

        register_page(&mut textures, page2, pma_config());
        set_page_image(&mut textures, &page2, image.id());
        prepare_image(&mut textures, image.id(), &mut images, false);
        assert_eq!(images.get(image.id()).unwrap().data, prepared);

        images.get_mut_untracked(image.id()).unwrap().data = Some(raw);
        prepare_image(&mut textures, image.id(), &mut images, true);
        assert_eq!(images.get(image.id()).unwrap().data, prepared);

        unregister_page(&mut textures, &page1);
        assert!(textures.pma_prepared.contains_key(&image.id()));
        unregister_page(&mut textures, &page2);
        assert!(!textures.pma_prepared.contains_key(&image.id()));
        assert!(!textures.pages_by_image.contains_key(&image.id()));
    }
}
