//! A server's 3D model on a mob (`horizon:model_entity`, docs/design/server-content-delivery.md
//! §5): skinned on the CPU and drawn as the entity's own polygons are, each triangle a quad
//! whose last corner repeats, with its texture from the entity atlas.
use super::{Mob, render::Atlas};
use crate::content_client::models;
use crate::mesher::Vertex;
use horizon_model_bake::Alpha;

/// `base` is the mob's model pose (`render::base_transform`): from it back to the entity's
/// turned space, with glTF's front (+z) where the entity faces.
fn model_space(base: glam::Mat4) -> glam::Mat4 {
    base * glam::Mat4::from_translation(glam::Vec3::new(0.0, 1.501, 0.0))
        * glam::Mat4::from_scale(glam::Vec3::new(-1.0, -1.0, 1.0))
        * glam::Mat4::from_rotation_y(std::f32::consts::PI)
}

/// sRGB 0..255 of a linear colour channel.
fn srgb(linear: f32) -> u32 {
    let c = linear.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round() as u32
}

/// `a` and `b` (ABGR) multiplied channel by channel.
fn multiply(a: u32, b: u32) -> u32 {
    (0..4).fold(0, |out, i| {
        let (x, y) = ((a >> (i * 8)) & 255, (b >> (i * 8)) & 255);
        out | ((x * y + 127) / 255) << (i * 8)
    })
}

/// Draws the server's model on `m`, if it has one: true when the mob's own model is not to
/// be drawn.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    m: &Mob,
    base: glam::Mat4,
    atlas: Atlas,
    light: u32,
    paint: u32,
    overlay: u32,
    out: &mut Vec<Vertex>,
) -> bool {
    if !models::any_attached() {
        return false;
    }
    let Some((server, attached)) = models::on_entity(m.id) else {
        return false;
    };
    let model = &server.model;
    let shown = &attached.shown;
    let place = model_space(base)
        * glam::Mat4::from_translation(glam::Vec3::from(shown.offset))
        * glam::Mat4::from_scale(glam::Vec3::splat(shown.scale));
    let normals = glam::Mat3::from_mat4(place).inverse().transpose();
    let (animation, seconds) = attached.seconds(model);
    let skin = model.skin(&model.pose(animation, seconds));
    // Each material's atlas rect and colour, found once.
    let white = atlas("horizon/white");
    let looks: Vec<Option<([f32; 4], u32, i8)>> = model
        .materials
        .iter()
        .map(|mat| {
            let rect = match mat.texture {
                Some(t) => server
                    .sprites
                    .get(t as usize)
                    .and_then(|s| s.as_deref())
                    .and_then(atlas)
                    .or(white)?,
                None => white?,
            };
            let [r, g, b, a] = mat.base_color;
            // A blended material draws as a cut-out one for now: entities' own pass.
            let alpha = match mat.alpha {
                Alpha::Opaque => 255,
                Alpha::Mask(_) | Alpha::Blend => srgb(a).max(1),
            };
            let color = alpha << 24 | srgb(b) << 16 | srgb(g) << 8 | srgb(r);
            let w = if mat.double_sided {
                -127
            } else {
                crate::mesher::SHADED_CULL_W
            };
            Some((rect, multiply(color, paint), w))
        })
        .collect();
    model.posed(&skin, |material, corners| {
        let Some(Some((rect, color, w))) = looks.get(material as usize).copied() else {
            return;
        };
        for i in [0, 1, 2, 2] {
            let c = corners[i];
            let n = (normals * c.normal).normalize_or_zero();
            let [u, v] = c.uv.map(|x| x.clamp(0.0, 1.0));
            out.push(Vertex {
                pos: place.transform_point3(c.position).to_array(),
                uv: [
                    rect[0] + (rect[2] - rect[0]) * u,
                    rect[1] + (rect[3] - rect[1]) * v,
                ],
                layer: overlay,
                color,
                light,
                normal: [
                    (n.x * 127.0) as i8,
                    (n.y * 127.0) as i8,
                    (n.z * 127.0) as i8,
                    w,
                ],
                glint_uv: [0.0; 2],
            });
        }
    });
    shown.replaces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_model_space_stands_on_the_feet_facing_the_entity_s_front() {
        // A mob at the origin facing south (+z): the base vanilla gives it.
        let base = glam::Mat4::from_rotation_y(std::f32::consts::PI)
            * glam::Mat4::from_scale(glam::Vec3::new(-1.0, -1.0, 1.0))
            * glam::Mat4::from_translation(glam::Vec3::new(0.0, -1.501, 0.0));
        let space = model_space(base);
        assert!(space.transform_point3(glam::Vec3::ZERO).length() < 1e-5);
        assert!((space.transform_point3(glam::Vec3::Y) - glam::Vec3::Y).length() < 1e-5);
        // glTF's front, +z, is where the entity looks.
        assert!((space.transform_vector3(glam::Vec3::Z) - glam::Vec3::Z).length() < 1e-5);
    }

    #[test]
    fn colours_multiply_and_linear_becomes_srgb() {
        assert_eq!(multiply(0xFFFF_FFFF, 0x8040_20FF), 0x8040_20FF);
        assert_eq!(multiply(0xFF00_00FF, 0xFFFF_FFFF), 0xFF00_00FF);
        assert_eq!((srgb(0.0), srgb(1.0), srgb(0.214_041_14)), (0, 255, 128));
    }
}
