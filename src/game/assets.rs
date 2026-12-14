use std::{path::Path, sync::Arc};

use bevy::{
    asset::{AssetLoader, LoadContext, io::Reader},
    prelude::*,
    reflect::TypePath,
};
use spine_runtime::atlas::AtlasError;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SpineLoaderError {
    #[error("Could not load file: {0}")]
    Io(#[from] std::io::Error),
    #[error("Spine error: {0}")]
    Spine(#[from] AtlasError),
}

/// Bevy asset for [`spine_runtime::Atlas`], loaded from `.atlas` files.
///
/// For loading a complete skeleton, see [`SkeletonData`].
#[derive(Asset, Debug, Clone, Reflect)]
#[reflect(opaque)]
pub struct Atlas {
    pub atlas: Arc<spine_runtime::Atlas>,
    pub(crate) images: Vec<Option<Handle<Image>>>,
}
impl From<Arc<spine_runtime::Atlas>> for Atlas {
    fn from(atlas: Arc<spine_runtime::Atlas>) -> Self {
        Self {
            images: vec![None; atlas.pages.len()],
            atlas,
        }
    }
}
impl Atlas {
    pub fn parse(bytes: &[u8], dir: &Path) -> Result<Self, SpineLoaderError> {
        let text = std::str::from_utf8(bytes).map_err(std::io::Error::other)?;
        let mut atlas = spine_runtime::Atlas::parse(text)?;
        for page in &mut atlas.pages {
            page.name = dir.join(&page.name).to_string_lossy().replace('\\', "/");
        }
        Ok(Arc::new(atlas).into())
    }
}

#[derive(Default, TypePath)]
pub(crate) struct AtlasLoader;

impl AssetLoader for AtlasLoader {
    type Asset = Atlas;
    type Settings = ();
    type Error = SpineLoaderError;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _settings: &Self::Settings,
        load_context: &mut LoadContext<'_>,
    ) -> Result<Self::Asset, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let atlas_dir = load_context
            .path()
            .path()
            .parent()
            .unwrap_or_else(|| Path::new(""));

        Atlas::parse(&bytes, atlas_dir)
    }

    fn extensions(&self) -> &[&str] {
        &["atlas"]
    }
}

/// Bevy asset for [`spine_runtime::load::SkeletonJson`], loaded from `.json` files.
///
/// For loading a complete skeleton, see [`SkeletonData`].
#[derive(Asset, Debug, Clone, Reflect)]
pub struct SkeletonJson {
    pub json: Vec<u8>,
}

#[derive(Default, TypePath)]
pub(crate) struct SkeletonJsonLoader;

impl AssetLoader for SkeletonJsonLoader {
    type Asset = SkeletonJson;
    type Settings = ();
    type Error = SpineLoaderError;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _settings: &Self::Settings,
        _load_context: &mut LoadContext<'_>,
    ) -> Result<Self::Asset, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        Ok(SkeletonJson {
            json: bytes.to_vec(),
        })
    }

    fn extensions(&self) -> &[&str] {
        &["json"]
    }
}

/// Bevy asset for [`spine_runtime::load::SkeletonBinary`], loaded from `.skel` files.
///
/// For loading a complete skeleton, see [`SkeletonData`].
#[derive(Asset, Debug, Clone, Reflect)]
pub struct SkeletonBinary {
    pub binary: Vec<u8>,
}

#[derive(Default, TypePath)]
pub(crate) struct SkeletonBinaryLoader;

impl AssetLoader for SkeletonBinaryLoader {
    type Asset = SkeletonBinary;
    type Settings = ();
    type Error = SpineLoaderError;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _settings: &Self::Settings,
        _load_context: &mut LoadContext<'_>,
    ) -> Result<Self::Asset, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        Ok(SkeletonBinary {
            binary: bytes.to_vec(),
        })
    }

    fn extensions(&self) -> &[&str] {
        &["skel"]
    }
}

/// Bevy asset for [`spine_runtime::SkeletonData`], loaded asynchronously from [`Atlas`] and a
/// skeleton (either [`SkeletonJson`] or [`SkeletonBinary`]).
///
/// See [`SkeletonData::new_from_json`] or [`SkeletonData::new_from_binary`].
#[derive(Asset, Debug, Clone, Reflect)]
pub struct SkeletonData {
    pub atlas_handle: Handle<Atlas>,
    pub kind: SkeletonDataKind,
    pub status: SkeletonDataStatus,
    pub premultiplied_alpha: bool,
}

#[derive(Debug, Clone, Reflect)]
pub enum SkeletonDataKind {
    BinaryFile(Handle<SkeletonBinary>),
    JsonFile(Handle<SkeletonJson>),
}

#[derive(Debug, Clone, Reflect)]
#[reflect(opaque)]
pub enum SkeletonDataStatus {
    /// The skeleton data and every resolved atlas page image are ready to render.
    ///
    /// The Spine plugin does not enter this state until all page images have loaded and any
    /// required premultiplied-alpha correction has succeeded.
    Loaded(Arc<spine_runtime::SkeletonData>),
    /// The skeleton source, atlas, or one or more atlas page images are still loading.
    Loading,
    /// The skeleton source, atlas, page image, or page preparation failed.
    Failed,
}

impl SkeletonData {
    /// Load a Spine skeleton from a JSON file.
    ///
    /// ```
    /// use bevy::prelude::*;
    /// use spine_bevy::prelude::*;
    ///
    /// // bevy system:
    /// fn load_skeleton_json(
    ///     mut skeletons: ResMut<Assets<SkeletonData>>,
    ///     asset_server: Res<AssetServer>,
    ///
    ///     mut commands: Commands,
    /// ) {
    ///     // load the skeleton (can be reused for multiple entities)
    ///     let skeleton = SkeletonDataHandle(skeletons.add(SkeletonData::new_from_json(
    ///         asset_server.load("./skeleton.json"),
    ///         asset_server.load("./skeleton.atlas"),
    ///     )));
    ///
    ///     // to spawn the skeleton
    ///     commands.spawn(skeleton);
    /// }
    /// ```
    ///
    /// For more information on the loading process, see [`crate::SkeletonDataHandle`].
    pub fn new_from_json(json: Handle<SkeletonJson>, atlas: Handle<Atlas>) -> Self {
        Self {
            atlas_handle: atlas,
            kind: SkeletonDataKind::JsonFile(json),
            status: SkeletonDataStatus::Loading,
            premultiplied_alpha: false,
        }
    }

    /// Load a Spine skeleton from a binary file.
    ///
    /// ```
    /// use bevy::prelude::*;
    /// use spine_bevy::prelude::*;
    ///
    /// // bevy system:
    /// fn load_skeleton_binary(
    ///     mut skeletons: ResMut<Assets<SkeletonData>>,
    ///     asset_server: Res<AssetServer>,
    ///
    ///     mut commands: Commands,
    /// ) {
    ///     // load the skeleton (can be reused for multiple entities)
    ///     let skeleton = SkeletonDataHandle(skeletons.add(SkeletonData::new_from_binary(
    ///         asset_server.load("./skeleton.skel"),
    ///         asset_server.load("./skeleton.atlas"),
    ///     )));
    ///
    ///     // to spawn the skeleton
    ///     commands.spawn(skeleton);
    /// }
    /// ```
    ///
    /// For more information on the loading process, see [`crate::SkeletonDataHandle`].
    pub fn new_from_binary(binary: Handle<SkeletonBinary>, atlas: Handle<Atlas>) -> Self {
        Self {
            atlas_handle: atlas,
            kind: SkeletonDataKind::BinaryFile(binary),
            status: SkeletonDataStatus::Loading,
            premultiplied_alpha: false,
        }
    }

    pub fn is_loaded(&self) -> bool {
        matches!(&self.status, SkeletonDataStatus::Loaded(..))
    }

    pub fn skeleton_data(&self) -> Option<Arc<spine_runtime::SkeletonData>> {
        match &self.status {
            SkeletonDataStatus::Loaded(skeleton_data) => Some(skeleton_data.clone()),
            _ => None,
        }
    }
}
