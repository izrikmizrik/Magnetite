//! A server's 3D models (docs/design/server-content-delivery.md §5): a glTF 2.0 binary (`.glb`),
//! read once, checked against the limits below and baked into [`Model`], the form the game draws.
//! The baked model is kept in the content cache beside its source, under [`baked_name`], so the
//! next join reads it back with [`Model::decode`] instead of baking again.
//!
//! What is kept: triangle meshes (positions, normals, the first UV set), the base colour of
//! metallic-roughness materials and its texture, alpha modes, the node tree, skins and the
//! translation, rotation and scale animations. Everything a node carries is drawn through a
//! bone: a skinned mesh through its skin's joints, any other mesh through its own node. What is
//! not: morph targets, cameras, lights, normal and emissive maps, and anything outside the file
//! (a `.glb` holds its buffers and images; external files are refused).
use glam::{Mat4, Quat, Vec3};
use gltf::{
    animation::{Interpolation, Property, util::ReadOutputs},
    buffer::Source as BufferSource,
    image::Source as ImageSource,
    mesh::Mode,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

mod pose;
pub use pose::Corner;

/// The baker's version: a change to what [`bake`] makes bakes every model again.
pub const VERSION: u32 = 1;
/// The most triangles one model may have, every drawn copy of a mesh counted.
pub const MAX_TRIANGLES: usize = 200_000;
/// The most nodes one model may have.
pub const MAX_NODES: usize = 1024;
/// The most bones (a node with its inverse bind matrix) a model's vertices may ride.
pub const MAX_BONES: usize = 256;
/// The most textures one model may have.
pub const MAX_TEXTURES: usize = 32;
/// The most keyframes of all a model's animations together.
pub const MAX_KEYS: usize = 1 << 20;
/// The largest side a texture may claim before it is decoded.
pub const MAX_IMAGE_SIDE: u32 = 16384;

const MAGIC: &[u8; 4] = b"HMDL";

/// What a model may cost on this device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The largest texture side: a larger texture is halved until it fits.
    pub texture: u32,
    /// The most triangles.
    pub triangles: usize,
}
impl Limits {
    /// A PC's: textures up to 4096.
    pub const PC: Self = Self {
        texture: 4096,
        triangles: MAX_TRIANGLES,
    };
    /// A phone's: textures up to 1024.
    pub const PHONE: Self = Self {
        texture: 1024,
        triangles: MAX_TRIANGLES,
    };
    /// While models draw with the entity atlas: textures up to 1024 on every device.
    pub const ATLAS: Self = Self::PHONE;
}

/// The name the baked form of the file `hash_hex` has in the cache: the baker's version and the
/// limits are part of it, so a new baker or a smaller limit bakes again.
pub fn baked_name(hash_hex: &str, limits: &Limits) -> String {
    format!(
        "{hash_hex}-v{VERSION}-t{}-p{}.hmdl",
        limits.texture, limits.triangles
    )
}

/// A baked model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Model {
    /// Every node of the file, parents before their children.
    pub nodes: Vec<Node>,
    /// What vertices ride: a node and the matrix from the mesh's space to that node's.
    pub bones: Vec<Bone>,
    pub meshes: Vec<Mesh>,
    pub materials: Vec<Material>,
    pub textures: Vec<Texture>,
    pub animations: Vec<Animation>,
    /// The smallest box around the model at rest (glTF units: metres, a block each).
    pub bounds: [[f32; 3]; 2],
}

/// A node at rest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub name: String,
    pub parent: Option<u16>,
    pub translation: [f32; 3],
    /// A unit quaternion: x, y, z, w.
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bone {
    pub node: u16,
    /// By columns.
    pub inverse_bind: [f32; 16],
}

/// One primitive: its triangles and the material they are drawn with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mesh {
    pub material: u16,
    pub vertices: Vec<Vertex>,
    /// Three per triangle, counter-clockwise from the front.
    pub indices: Vec<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    /// Indices into [`Model::bones`].
    pub bones: [u16; 4],
    /// They add up to 1.
    pub weights: [f32; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Alpha {
    Opaque,
    /// Drawn where the alpha is at least the cutoff, not drawn elsewhere.
    Mask(f32),
    Blend,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Material {
    /// Linear RGBA, multiplied with the texture.
    pub base_color: [f32; 4],
    pub texture: Option<u16>,
    pub metallic: f32,
    pub roughness: f32,
    pub emissive: [f32; 3],
    pub alpha: Alpha,
    pub double_sided: bool,
}
impl Default for Material {
    /// glTF's default material.
    fn default() -> Self {
        Self {
            base_color: [1.0; 4],
            texture: None,
            metallic: 1.0,
            roughness: 1.0,
            emissive: [0.0; 3],
            alpha: Alpha::Opaque,
            double_sided: false,
        }
    }
}

/// sRGB RGBA pixels, row by row from the top.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Texture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Animation {
    pub name: String,
    /// Seconds: the last keyframe of any channel.
    pub duration: f32,
    pub channels: Vec<Channel>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Path {
    Translation,
    Rotation,
    Scale,
}

/// One property of one node over time. A cubic spline is kept as its keyframes, drawn linearly.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Channel {
    pub node: u16,
    pub path: Path,
    /// Hold each value until the next keyframe instead of blending.
    pub step: bool,
    /// Seconds, rising.
    pub times: Vec<f32>,
    /// One per time: xyz and 0 for a translation or a scale, xyzw for a rotation.
    pub values: Vec<[f32; 4]>,
}

/// Why a file could not be baked.
#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// Not a glTF 2.0 binary the reader takes.
    Unreadable(String),
    /// The file points outside itself (an external buffer or image).
    External,
    TooManyTriangles(usize),
    TooManyNodes(usize),
    TooManyBones(usize),
    TooManyTextures(usize),
    TooManyKeys(usize),
    /// An image that is neither PNG nor JPEG, or does not decode.
    Image(String),
    /// Indices or accessors that point past their data.
    Broken(&'static str),
    /// A baked model of another baker, or damaged.
    Baked(String),
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreadable(e) => write!(f, "not a glTF 2.0 binary: {e}"),
            Self::External => write!(f, "the model points to files outside it"),
            Self::TooManyTriangles(n) => write!(f, "{n} triangles, more than allowed"),
            Self::TooManyNodes(n) => write!(f, "{n} nodes, more than {MAX_NODES}"),
            Self::TooManyBones(n) => write!(f, "{n} bones, more than {MAX_BONES}"),
            Self::TooManyTextures(n) => write!(f, "{n} textures, more than {MAX_TEXTURES}"),
            Self::TooManyKeys(n) => write!(f, "{n} animation keyframes, more than {MAX_KEYS}"),
            Self::Image(e) => write!(f, "a texture: {e}"),
            Self::Broken(what) => write!(f, "broken {what}"),
            Self::Baked(e) => write!(f, "a baked model: {e}"),
        }
    }
}
impl std::error::Error for Error {}

impl Model {
    /// The baked file: a mark, the baker's version, then the model.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend(postcard::to_stdvec(self).expect("a model always encodes"));
        out
    }
    pub fn decode(data: &[u8]) -> Result<Self, Error> {
        let rest = data
            .strip_prefix(MAGIC)
            .ok_or_else(|| Error::Baked("no mark".into()))?;
        let (version, rest) = rest
            .split_first_chunk::<4>()
            .ok_or_else(|| Error::Baked("too short".into()))?;
        if u32::from_le_bytes(*version) != VERSION {
            return Err(Error::Baked("another baker's".into()));
        }
        postcard::from_bytes(rest).map_err(|e| Error::Baked(e.to_string()))
    }
    /// The triangles of all meshes.
    pub fn triangles(&self) -> usize {
        self.meshes.iter().map(|m| m.indices.len() / 3).sum()
    }
}

/// Bakes the `.glb` file `data` for a device with `limits`.
pub fn bake(data: &[u8], limits: &Limits) -> Result<Model, Error> {
    let gltf = gltf::Gltf::from_slice(data).map_err(|e| Error::Unreadable(e.to_string()))?;
    let blob = gltf.blob.as_deref().unwrap_or(&[]);
    let doc = &gltf.document;
    for buffer in doc.buffers() {
        if !matches!(buffer.source(), BufferSource::Bin) {
            return Err(Error::External);
        }
    }
    let get = |buffer: gltf::Buffer<'_>| -> Option<&[u8]> {
        matches!(buffer.source(), BufferSource::Bin).then_some(blob)
    };

    let count = doc.nodes().len();
    if count > MAX_NODES {
        return Err(Error::TooManyNodes(count));
    }
    // Parents, then an order with parents first.
    let mut parent = vec![None::<usize>; count];
    for node in doc.nodes() {
        for child in node.children() {
            parent[child.index()] = Some(node.index());
        }
    }
    let mut order = Vec::with_capacity(count);
    let mut placed = vec![false; count];
    fn place(
        i: usize,
        parent: &[Option<usize>],
        placed: &mut [bool],
        order: &mut Vec<usize>,
        depth: usize,
    ) {
        if placed[i] || depth > MAX_NODES {
            return;
        }
        if let Some(p) = parent[i] {
            place(p, parent, placed, order, depth + 1);
        }
        if !placed[i] {
            placed[i] = true;
            order.push(i);
        }
    }
    for i in 0..count {
        place(i, &parent, &mut placed, &mut order, 0);
    }
    if order.len() != count {
        return Err(Error::Broken("node tree"));
    }
    let mut new_index = vec![0u16; count];
    for (new, &old) in order.iter().enumerate() {
        new_index[old] = new as u16;
    }
    let all: Vec<gltf::Node<'_>> = doc.nodes().collect();
    let nodes: Vec<Node> = order
        .iter()
        .map(|&old| {
            let node = &all[old];
            let (translation, rotation, scale) = node.transform().decomposed();
            Node {
                name: node.name().unwrap_or("").to_owned(),
                parent: parent[old].map(|p| new_index[p]),
                translation,
                rotation,
                scale,
            }
        })
        .collect();
    let rest = rest_matrices(&nodes);

    // The nodes the scene draws: its roots and everything under them.
    let scene = doc.default_scene().or_else(|| doc.scenes().next());
    let mut drawn = Vec::new();
    let mut stack: Vec<gltf::Node<'_>> = match &scene {
        Some(scene) => scene.nodes().collect(),
        None => all
            .iter()
            .filter(|n| parent[n.index()].is_none())
            .cloned()
            .collect(),
    };
    let mut seen = vec![false; count];
    while let Some(node) = stack.pop() {
        if std::mem::replace(&mut seen[node.index()], true) {
            continue;
        }
        stack.extend(node.children());
        drawn.push(node);
    }
    drawn.sort_by_key(|n| new_index[n.index()]);

    let mut baker = Baker {
        limits,
        blob,
        bones: Vec::new(),
        bone_index: HashMap::new(),
        materials: Vec::new(),
        material_index: HashMap::new(),
        textures: Vec::new(),
        texture_index: HashMap::new(),
        triangles: 0,
    };
    let mut meshes = Vec::new();
    for node in &drawn {
        let Some(mesh) = node.mesh() else { continue };
        // The bones this node's vertices ride: the skin's joints, or the node itself.
        let skin_bones: Option<Vec<u16>> = match node.skin() {
            Some(skin) => {
                let inverse: Vec<[[f32; 4]; 4]> = skin
                    .reader(get)
                    .read_inverse_bind_matrices()
                    .map(|i| i.collect())
                    .unwrap_or_default();
                let mut out = Vec::new();
                for (j, joint) in skin.joints().enumerate() {
                    let m = inverse
                        .get(j)
                        .map_or(Mat4::IDENTITY, Mat4::from_cols_array_2d);
                    out.push(baker.bone(new_index[joint.index()], m)?);
                }
                Some(out)
            }
            None => None,
        };
        let own = baker.bone(new_index[node.index()], Mat4::IDENTITY)?;
        for primitive in mesh.primitives() {
            if let Some(m) = baker.primitive(&primitive, skin_bones.as_deref(), own)? {
                meshes.push(m);
            }
        }
    }

    let mut keys = 0usize;
    let mut animations = Vec::new();
    for animation in doc.animations() {
        let mut channels = Vec::new();
        let mut duration = 0.0f32;
        for channel in animation.channels() {
            let path = match channel.target().property() {
                Property::Translation => Path::Translation,
                Property::Rotation => Path::Rotation,
                Property::Scale => Path::Scale,
                Property::MorphTargetWeights => continue,
            };
            let reader = channel.reader(get);
            let Some(times) = reader.read_inputs() else {
                continue;
            };
            let times: Vec<f32> = times.collect();
            let Some(outputs) = reader.read_outputs() else {
                continue;
            };
            let mut values: Vec<[f32; 4]> = match outputs {
                ReadOutputs::Translations(v) | ReadOutputs::Scales(v) => {
                    v.map(|[x, y, z]| [x, y, z, 0.0]).collect()
                }
                ReadOutputs::Rotations(v) => v.into_f32().collect(),
                ReadOutputs::MorphTargetWeights(_) => continue,
            };
            let interpolation = channel.sampler().interpolation();
            if interpolation == Interpolation::CubicSpline {
                // In-tangent, value, out-tangent per keyframe: the values only.
                values = values.chunks_exact(3).map(|c| c[1]).collect();
            }
            if values.len() != times.len()
                || times
                    .windows(2)
                    .any(|w| w[0].partial_cmp(&w[1]).is_none_or(|o| o.is_gt()))
            {
                return Err(Error::Broken("animation keyframes"));
            }
            keys += times.len();
            if keys > MAX_KEYS {
                return Err(Error::TooManyKeys(keys));
            }
            duration = duration.max(times.last().copied().unwrap_or(0.0));
            channels.push(Channel {
                node: new_index[channel.target().node().index()],
                path,
                step: interpolation == Interpolation::Step,
                times,
                values,
            });
        }
        animations.push(Animation {
            name: animation.name().unwrap_or("").to_owned(),
            duration,
            channels,
        });
    }

    let bounds = bounds(&meshes, &baker.bones, &rest);
    Ok(Model {
        nodes,
        bones: baker.bones,
        meshes,
        materials: baker.materials,
        textures: baker.textures,
        animations,
        bounds,
    })
}

/// Each node's matrix at rest, in the model's space (parents come first).
pub fn rest_matrices(nodes: &[Node]) -> Vec<Mat4> {
    let mut out: Vec<Mat4> = Vec::with_capacity(nodes.len());
    for node in nodes {
        let local = Mat4::from_scale_rotation_translation(
            Vec3::from(node.scale),
            Quat::from_array(node.rotation).normalize(),
            Vec3::from(node.translation),
        );
        let world = match node.parent {
            Some(p) => out[p as usize] * local,
            None => local,
        };
        out.push(world);
    }
    out
}

fn bounds(meshes: &[Mesh], bones: &[Bone], rest: &[Mat4]) -> [[f32; 3]; 2] {
    let skin: Vec<Mat4> = bones
        .iter()
        .map(|b| rest[b.node as usize] * Mat4::from_cols_array(&b.inverse_bind))
        .collect();
    let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
    for v in meshes.iter().flat_map(|m| &m.vertices) {
        let mut p = Vec3::ZERO;
        for (b, w) in v.bones.iter().zip(v.weights) {
            if w > 0.0 {
                p += skin[*b as usize].transform_point3(Vec3::from(v.position)) * w;
            }
        }
        lo = lo.min(p);
        hi = hi.max(p);
    }
    if lo.x > hi.x {
        return [[0.0; 3]; 2];
    }
    [lo.to_array(), hi.to_array()]
}

struct Baker<'a> {
    limits: &'a Limits,
    blob: &'a [u8],
    bones: Vec<Bone>,
    bone_index: HashMap<(u16, [u32; 16]), u16>,
    materials: Vec<Material>,
    material_index: HashMap<Option<usize>, u16>,
    textures: Vec<Texture>,
    texture_index: HashMap<usize, u16>,
    triangles: usize,
}

impl Baker<'_> {
    fn bone(&mut self, node: u16, inverse_bind: Mat4) -> Result<u16, Error> {
        let cols = inverse_bind.to_cols_array();
        let key = (node, cols.map(f32::to_bits));
        if let Some(&i) = self.bone_index.get(&key) {
            return Ok(i);
        }
        if self.bones.len() >= MAX_BONES {
            return Err(Error::TooManyBones(self.bones.len() + 1));
        }
        let i = self.bones.len() as u16;
        self.bones.push(Bone {
            node,
            inverse_bind: cols,
        });
        self.bone_index.insert(key, i);
        Ok(i)
    }

    fn primitive(
        &mut self,
        primitive: &gltf::Primitive<'_>,
        skin: Option<&[u16]>,
        own: u16,
    ) -> Result<Option<Mesh>, Error> {
        let blob = self.blob;
        let get = |buffer: gltf::Buffer<'_>| -> Option<&[u8]> {
            matches!(buffer.source(), BufferSource::Bin).then_some(blob)
        };
        let reader = primitive.reader(get);
        let Some(positions) = reader.read_positions() else {
            return Ok(None);
        };
        let positions: Vec<[f32; 3]> = positions.collect();
        let n = positions.len();
        let flat: Vec<u32> = match reader.read_indices() {
            Some(i) => i.into_u32().collect(),
            None => (0..n as u32).collect(),
        };
        if flat.iter().any(|&i| i as usize >= n) {
            return Err(Error::Broken("indices"));
        }
        let indices: Vec<u32> = match primitive.mode() {
            Mode::Triangles => flat.chunks_exact(3).flatten().copied().collect(),
            Mode::TriangleStrip => (0..flat.len().saturating_sub(2))
                .flat_map(|i| {
                    if i % 2 == 0 {
                        [flat[i], flat[i + 1], flat[i + 2]]
                    } else {
                        [flat[i + 1], flat[i], flat[i + 2]]
                    }
                })
                .collect(),
            Mode::TriangleFan => (1..flat.len().saturating_sub(1))
                .flat_map(|i| [flat[0], flat[i], flat[i + 1]])
                .collect(),
            Mode::Points | Mode::Lines | Mode::LineLoop | Mode::LineStrip => return Ok(None),
        };
        self.triangles += indices.len() / 3;
        if self.triangles > self.limits.triangles {
            return Err(Error::TooManyTriangles(self.triangles));
        }
        let normals: Vec<[f32; 3]> = match reader.read_normals() {
            Some(v) => v.collect(),
            None => smooth_normals(&positions, &indices),
        };
        let uvs: Vec<[f32; 2]> = reader
            .read_tex_coords(0)
            .map(|t| t.into_f32().collect())
            .unwrap_or_default();
        let joints: Vec<[u16; 4]> = reader
            .read_joints(0)
            .map(|j| j.into_u16().collect())
            .unwrap_or_default();
        let weights: Vec<[f32; 4]> = reader
            .read_weights(0)
            .map(|w| w.into_f32().collect())
            .unwrap_or_default();
        let skinned = skin.is_some() && joints.len() == n && weights.len() == n;
        let mut vertices = Vec::with_capacity(n);
        for i in 0..n {
            let (bones, weights) = if skinned {
                let skin = skin.expect("checked");
                let mut bones = [own; 4];
                for (slot, &joint) in bones.iter_mut().zip(&joints[i]) {
                    *slot = *skin
                        .get(joint as usize)
                        .ok_or(Error::Broken("joint indices"))?;
                }
                let w = weights[i].map(|w| w.max(0.0));
                let sum: f32 = w.iter().sum();
                if sum > 0.0 {
                    (bones, w.map(|w| w / sum))
                } else {
                    ([own; 4], [1.0, 0.0, 0.0, 0.0])
                }
            } else {
                ([own; 4], [1.0, 0.0, 0.0, 0.0])
            };
            vertices.push(Vertex {
                position: positions[i],
                normal: normals.get(i).copied().unwrap_or([0.0, 1.0, 0.0]),
                uv: uvs.get(i).copied().unwrap_or([0.0; 2]),
                bones,
                weights,
            });
        }
        let material = self.material(primitive.material())?;
        Ok(Some(Mesh {
            material,
            vertices,
            indices,
        }))
    }

    fn material(&mut self, material: gltf::Material<'_>) -> Result<u16, Error> {
        if let Some(&i) = self.material_index.get(&material.index()) {
            return Ok(i);
        }
        let pbr = material.pbr_metallic_roughness();
        let texture = match pbr.base_color_texture() {
            Some(info) => Some(self.texture(info.texture().source())?),
            None => None,
        };
        let alpha = match material.alpha_mode() {
            gltf::material::AlphaMode::Opaque => Alpha::Opaque,
            gltf::material::AlphaMode::Mask => Alpha::Mask(material.alpha_cutoff().unwrap_or(0.5)),
            gltf::material::AlphaMode::Blend => Alpha::Blend,
        };
        let i = self.materials.len() as u16;
        self.materials.push(Material {
            base_color: pbr.base_color_factor(),
            texture,
            metallic: pbr.metallic_factor(),
            roughness: pbr.roughness_factor(),
            emissive: material.emissive_factor(),
            alpha,
            double_sided: material.double_sided(),
        });
        self.material_index.insert(material.index(), i);
        Ok(i)
    }

    fn texture(&mut self, image: gltf::Image<'_>) -> Result<u16, Error> {
        if let Some(&i) = self.texture_index.get(&image.index()) {
            return Ok(i);
        }
        if self.textures.len() >= MAX_TEXTURES {
            return Err(Error::TooManyTextures(self.textures.len() + 1));
        }
        let (bytes, mime) = match image.source() {
            ImageSource::View { view, mime_type } => {
                let start = view.offset();
                let end = start + view.length();
                let bytes = self
                    .blob
                    .get(start..end)
                    .ok_or(Error::Broken("image view"))?;
                (bytes, mime_type)
            }
            ImageSource::Uri { .. } => return Err(Error::External),
        };
        let texture = shrink(decode_image(bytes, mime)?, self.limits.texture);
        let i = self.textures.len() as u16;
        self.textures.push(texture);
        self.texture_index.insert(image.index(), i);
        Ok(i)
    }
}

/// Vertex normals averaged from the faces around each vertex, weighted by area.
fn smooth_normals(positions: &[[f32; 3]], indices: &[u32]) -> Vec<[f32; 3]> {
    let mut sum = vec![Vec3::ZERO; positions.len()];
    for t in indices.chunks_exact(3) {
        let [a, b, c] = [t[0], t[1], t[2]].map(|i| Vec3::from(positions[i as usize]));
        let n = (b - a).cross(c - a);
        for &i in t {
            sum[i as usize] += n;
        }
    }
    sum.into_iter()
        .map(|n| n.try_normalize().unwrap_or(Vec3::Y).to_array())
        .collect()
}

fn decode_image(bytes: &[u8], mime: &str) -> Result<Texture, Error> {
    let image = |e: &dyn std::fmt::Display| Error::Image(e.to_string());
    let png = bytes.starts_with(b"\x89PNG");
    if png || mime == "image/png" {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info().map_err(|e| image(&e))?;
        let info = reader.info();
        if info.width > MAX_IMAGE_SIDE || info.height > MAX_IMAGE_SIDE {
            return Err(Error::Image(format!(
                "{}×{} pixels",
                info.width, info.height
            )));
        }
        let mut buf = vec![
            0;
            reader
                .output_buffer_size()
                .ok_or(Error::Image("too large".into()))?
        ];
        let frame = reader.next_frame(&mut buf).map_err(|e| image(&e))?;
        buf.truncate(frame.buffer_size());
        let rgba = match frame.color_type {
            png::ColorType::Rgba => buf,
            png::ColorType::Rgb => buf
                .chunks_exact(3)
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect(),
            png::ColorType::GrayscaleAlpha => buf
                .chunks_exact(2)
                .flat_map(|p| [p[0], p[0], p[0], p[1]])
                .collect(),
            png::ColorType::Grayscale => buf.iter().flat_map(|&g| [g, g, g, 255]).collect(),
            png::ColorType::Indexed => return Err(Error::Image("an unexpanded palette".into())),
        };
        return Ok(Texture {
            width: frame.width,
            height: frame.height,
            rgba,
        });
    }
    if bytes.starts_with(&[0xFF, 0xD8]) || mime == "image/jpeg" {
        use zune_jpeg::zune_core::{colorspace::ColorSpace, options::DecoderOptions};
        let options = DecoderOptions::default()
            .jpeg_set_out_colorspace(ColorSpace::RGBA)
            .set_max_width(MAX_IMAGE_SIDE as usize)
            .set_max_height(MAX_IMAGE_SIDE as usize);
        let mut decoder = zune_jpeg::JpegDecoder::new_with_options(bytes, options);
        let rgba = decoder
            .decode()
            .map_err(|e| Error::Image(format!("{e:?}")))?;
        let (width, height) = decoder
            .dimensions()
            .ok_or_else(|| Error::Image("no size".into()))?;
        return Ok(Texture {
            width: width as u32,
            height: height as u32,
            rgba,
        });
    }
    Err(Error::Image(format!("{mime:?} is neither PNG nor JPEG")))
}

/// Halves `texture` (averaging 2×2 pixels) until neither side is over `side`.
fn shrink(mut texture: Texture, side: u32) -> Texture {
    let side = side.max(1);
    while texture.width > side || texture.height > side {
        let (w, h) = ((texture.width / 2).max(1), (texture.height / 2).max(1));
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                for c in 0..4 {
                    let mut sum = 0u32;
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let sx = (x * 2 + dx).min(texture.width - 1);
                        let sy = (y * 2 + dy).min(texture.height - 1);
                        sum += texture.rgba[((sy * texture.width + sx) * 4 + c) as usize] as u32;
                    }
                    rgba[((y * w + x) * 4 + c) as usize] = (sum / 4) as u8;
                }
            }
        }
        texture = Texture {
            width: w,
            height: h,
            rgba,
        };
    }
    texture
}

#[cfg(test)]
mod tests;
