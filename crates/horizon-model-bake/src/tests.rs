use super::*;
use serde_json::{Value, json};

/// A `.glb` put together by hand: the buffer's views and accessors as they are added.
#[derive(Default)]
struct Glb {
    bin: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}
impl Glb {
    fn view(&mut self, bytes: &[u8]) -> usize {
        while !self.bin.len().is_multiple_of(4) {
            self.bin.push(0);
        }
        self.views
            .push(json!({"buffer": 0, "byteOffset": self.bin.len(), "byteLength": bytes.len()}));
        self.bin.extend_from_slice(bytes);
        self.views.len() - 1
    }
    fn floats(&mut self, values: &[f32], kind: &str) -> usize {
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let per = match kind {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            "MAT4" => 16,
            _ => unreachable!(),
        };
        let view = self.view(&bytes);
        let mut accessor = json!({"bufferView": view, "componentType": 5126, "count": values.len() / per, "type": kind});
        if kind == "VEC3" {
            let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
            for v in values.chunks(3) {
                for i in 0..3 {
                    lo[i] = lo[i].min(v[i]);
                    hi[i] = hi[i].max(v[i]);
                }
            }
            accessor["min"] = json!(lo);
            accessor["max"] = json!(hi);
        }
        self.accessors.push(accessor);
        self.accessors.len() - 1
    }
    fn shorts(&mut self, values: &[u16], kind: &str, count: usize) -> usize {
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let view = self.view(&bytes);
        self.accessors
            .push(json!({"bufferView": view, "componentType": 5123, "count": count, "type": kind}));
        self.accessors.len() - 1
    }
    fn finish(self, mut doc: Value) -> Vec<u8> {
        doc["asset"] = json!({"version": "2.0"});
        doc["buffers"] = json!([{"byteLength": self.bin.len()}]);
        doc["bufferViews"] = json!(self.views);
        doc["accessors"] = json!(self.accessors);
        pack(&doc, self.bin)
    }
}

fn pack(doc: &Value, mut bin: Vec<u8>) -> Vec<u8> {
    let mut text = serde_json::to_vec(doc).unwrap();
    while !text.len().is_multiple_of(4) {
        text.push(b' ');
    }
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let total = 12 + 8 + text.len() + 8 + bin.len();
    let mut out = b"glTF".to_vec();
    out.extend(2u32.to_le_bytes());
    out.extend((total as u32).to_le_bytes());
    out.extend((text.len() as u32).to_le_bytes());
    out.extend(0x4E4F_534Au32.to_le_bytes());
    out.extend(text);
    out.extend((bin.len() as u32).to_le_bytes());
    out.extend(0x004E_4942u32.to_le_bytes());
    out.extend(bin);
    out
}

fn png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(rgba)
        .unwrap();
    out
}

/// One textured triangle on a moved node, its texture 4×4.
fn triangle() -> Vec<u8> {
    let mut g = Glb::default();
    let pos = g.floats(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0], "VEC3");
    let uv = g.floats(&[0.0, 0.0, 1.0, 0.0, 0.0, 1.0], "VEC2");
    let idx = g.shorts(&[0, 1, 2], "SCALAR", 3);
    let pixels: Vec<u8> = (0..16).flat_map(|i| [i * 16, 0, 0, 255]).collect();
    let image = g.view(&png(4, 4, &pixels));
    g.finish(json!({
        "scene": 0,
        "scenes": [{"nodes": [0]}],
        "nodes": [{"name": "body", "mesh": 0, "translation": [0.0, 2.0, 0.0]}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": pos, "TEXCOORD_0": uv}, "indices": idx, "material": 0}]}],
        "materials": [{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}, "metallicFactor": 0.0}, "alphaMode": "MASK", "doubleSided": true}],
        "textures": [{"source": 0}],
        "images": [{"bufferView": image, "mimeType": "image/png"}],
    }))
}

#[test]
fn a_triangle_bakes_with_its_material_and_texture() {
    let model = bake(&triangle(), &Limits::PC).unwrap();
    assert_eq!(model.triangles(), 1);
    assert_eq!(model.nodes[0].name, "body");
    let mesh = &model.meshes[0];
    assert_eq!(mesh.indices, [0, 1, 2]);
    // No normals in the file: the face's own, towards +z.
    assert_eq!(mesh.vertices[0].normal, [0.0, 0.0, 1.0]);
    assert_eq!(mesh.vertices[1].uv, [1.0, 0.0]);
    let material = &model.materials[mesh.material as usize];
    assert_eq!(material.alpha, Alpha::Mask(0.5));
    assert!(material.double_sided);
    assert_eq!(material.metallic, 0.0);
    let texture = &model.textures[material.texture.unwrap() as usize];
    assert_eq!((texture.width, texture.height), (4, 4));
    // The node lifts it two up.
    assert_eq!(model.bounds, [[0.0, 2.0, 0.0], [1.0, 3.0, 0.0]]);
}

#[test]
fn a_large_texture_is_halved_to_the_limit() {
    let limits = Limits {
        texture: 2,
        ..Limits::PC
    };
    let model = bake(&triangle(), &limits).unwrap();
    let texture = &model.textures[0];
    assert_eq!((texture.width, texture.height), (2, 2));
    // Row 0's first two pixels are 0 and 16, row 1's 64 and 80: their mean.
    assert_eq!(texture.rgba[0], 40);
}

#[test]
fn too_many_triangles_are_refused() {
    let limits = Limits {
        triangles: 0,
        ..Limits::PC
    };
    assert_eq!(bake(&triangle(), &limits), Err(Error::TooManyTriangles(1)));
}

#[test]
fn a_file_pointing_outside_itself_is_refused() {
    let doc =
        json!({"asset": {"version": "2.0"}, "buffers": [{"byteLength": 4, "uri": "data.bin"}]});
    assert_eq!(
        bake(&pack(&doc, vec![0; 4]), &Limits::PC),
        Err(Error::External)
    );
    assert!(matches!(
        bake(b"not a model", &Limits::PC),
        Err(Error::Unreadable(_))
    ));
}

#[test]
fn a_skin_rides_its_joints_and_its_animation_is_kept() {
    let mut g = Glb::default();
    let pos = g.floats(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0], "VEC3");
    let joints = g.shorts(&[0, 1, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0], "VEC4", 3);
    let weights = g.floats(
        &[1.0, 0.0, 0.0, 0.0, 0.5, 0.5, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0],
        "VEC4",
    );
    let mut ibm = Vec::new();
    ibm.extend(Mat4::IDENTITY.to_cols_array());
    ibm.extend(Mat4::from_translation(Vec3::new(0.0, -1.0, 0.0)).to_cols_array());
    let ibm = g.floats(&ibm, "MAT4");
    let times = g.floats(&[0.0, 1.5], "SCALAR");
    let turns = g.floats(
        &[
            0.0,
            0.0,
            0.0,
            1.0,
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
        ],
        "VEC4",
    );
    let glb = g.finish(json!({
        "scenes": [{"nodes": [2, 0]}],
        // The arm comes before its parent in the file.
        "nodes": [
            {"name": "skinned", "mesh": 0, "skin": 0},
            {"name": "arm", "translation": [0.0, 1.0, 0.0]},
            {"name": "root", "children": [1]},
        ],
        "meshes": [{"primitives": [{"attributes": {"POSITION": pos, "JOINTS_0": joints, "WEIGHTS_0": weights}}]}],
        "skins": [{"joints": [2, 1], "inverseBindMatrices": ibm}],
        "animations": [{
            "name": "wave",
            "samplers": [{"input": times, "output": turns, "interpolation": "STEP"}],
            "channels": [{"sampler": 0, "target": {"node": 1, "path": "rotation"}}],
        }],
    }));
    let model = bake(&glb, &Limits::PC).unwrap();
    // Parents first: root, then the arm.
    let name = |i: u16| model.nodes[i as usize].name.as_str();
    let root = model.nodes.iter().position(|n| n.name == "root").unwrap();
    let arm = model.nodes.iter().position(|n| n.name == "arm").unwrap();
    assert!(root < arm);
    assert_eq!(model.nodes[arm].parent, Some(root as u16));
    let v = &model.meshes[0].vertices;
    assert_eq!(name(model.bones[v[0].bones[0] as usize].node), "root");
    assert_eq!(name(model.bones[v[2].bones[0] as usize].node), "arm");
    assert_eq!(v[1].weights, [0.5, 0.5, 0.0, 0.0]);
    // Weights are made to add up to one.
    assert_eq!(v[2].weights, [1.0, 0.0, 0.0, 0.0]);
    let wave = &model.animations[0];
    assert_eq!((wave.name.as_str(), wave.duration), ("wave", 1.5));
    let channel = &wave.channels[0];
    assert_eq!(
        (name(channel.node), channel.path, channel.step),
        ("arm", Path::Rotation, true)
    );
    assert_eq!(
        channel.values[1],
        [
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
            0.0,
            std::f32::consts::FRAC_1_SQRT_2
        ]
    );
    // At rest the arm's vertex is back where the mesh put it.
    assert!((model.bounds[1][1] - 1.0).abs() < 1e-6);
}

#[test]
fn a_baked_model_reads_back_and_another_baker_s_does_not() {
    let model = bake(&triangle(), &Limits::PC).unwrap();
    let bytes = model.encode();
    assert_eq!(Model::decode(&bytes).unwrap(), model);
    let mut old = bytes.clone();
    old[4] = old[4].wrapping_add(1);
    assert!(matches!(Model::decode(&old), Err(Error::Baked(_))));
    assert_ne!(
        baked_name("ab", &Limits::PC),
        baked_name("ab", &Limits::PHONE)
    );
}

#[test]
fn a_posed_model_moves_with_its_animation() {
    let mut g = Glb::default();
    let pos = g.floats(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0], "VEC3");
    let times = g.floats(&[0.0, 2.0], "SCALAR");
    let moves = g.floats(&[0.0, 0.0, 0.0, 4.0, 0.0, 0.0], "VEC3");
    let glb = g.finish(json!({
        "scenes": [{"nodes": [0]}],
        "nodes": [{"name": "box", "mesh": 0}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": pos}}]}],
        "animations": [{
            "name": "slide",
            "samplers": [{"input": times, "output": moves}],
            "channels": [{"sampler": 0, "target": {"node": 0, "path": "translation"}}],
        }],
    }));
    let model = bake(&glb, &Limits::PC).unwrap();
    let slide = model.animation("slide");
    assert!(slide.is_some());
    let corners = |seconds: f32| {
        let skin = model.skin(&model.pose(slide, seconds));
        let mut out = Vec::new();
        model.posed(&skin, |_, t| out.push(t));
        out
    };
    // Half way, two along x; the animation loops after its two seconds.
    assert_eq!(corners(1.0)[0][1].position, Vec3::new(3.0, 0.0, 0.0));
    assert_eq!(corners(3.0)[0][1].position, Vec3::new(3.0, 0.0, 0.0));
    assert_eq!(corners(1.0)[0][0].normal, Vec3::Z);
    // At rest without one.
    let rest = model.skin(&model.pose(None, 1.0));
    let mut first = None;
    model.posed(&rest, |_, t| first = first.or(Some(t[1].position)));
    assert_eq!(first, Some(Vec3::X));
}
