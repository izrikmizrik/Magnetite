//! A baked model posed: its animations sampled at a time, its nodes' matrices, and its triangles
//! skinned on the CPU with them. The game draws what [`Model::posed`] gives.
use crate::{Channel, Model, Path};
use glam::{Mat3, Mat4, Quat, Vec3};

/// One corner of a posed triangle, in the model's space (a block each).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Corner {
    pub position: Vec3,
    /// Unit length.
    pub normal: Vec3,
    pub uv: [f32; 2],
}

impl Model {
    /// The animation called `name`, if the model has it.
    pub fn animation(&self, name: &str) -> Option<usize> {
        self.animations.iter().position(|a| a.name == name)
    }

    /// Each node's matrix in the model's space with `animation` at `seconds` (looped over its
    /// duration), or at rest without one.
    pub fn pose(&self, animation: Option<usize>, seconds: f32) -> Vec<Mat4> {
        let mut trs: Vec<(Vec3, Quat, Vec3)> = self
            .nodes
            .iter()
            .map(|n| {
                (
                    Vec3::from(n.translation),
                    Quat::from_array(n.rotation).normalize(),
                    Vec3::from(n.scale),
                )
            })
            .collect();
        if let Some(animation) = animation.and_then(|i| self.animations.get(i)) {
            let t = if animation.duration > 0.0 && seconds.is_finite() {
                seconds.rem_euclid(animation.duration)
            } else {
                0.0
            };
            for channel in &animation.channels {
                let Some(node) = trs.get_mut(channel.node as usize) else {
                    continue;
                };
                let Some(value) = sample(channel, t) else {
                    continue;
                };
                match channel.path {
                    Path::Translation => node.0 = Vec3::new(value[0], value[1], value[2]),
                    Path::Rotation => node.1 = Quat::from_array(value).normalize(),
                    Path::Scale => node.2 = Vec3::new(value[0], value[1], value[2]),
                }
            }
        }
        let mut out: Vec<Mat4> = Vec::with_capacity(trs.len());
        for (node, (t, r, s)) in self.nodes.iter().zip(trs) {
            let local = Mat4::from_scale_rotation_translation(s, r, t);
            out.push(match node.parent {
                Some(p) => out[p as usize] * local,
                None => local,
            });
        }
        out
    }

    /// The bones' skinning matrices for the nodes' matrices `pose`.
    pub fn skin(&self, pose: &[Mat4]) -> Vec<Mat4> {
        self.bones
            .iter()
            .map(|b| {
                pose.get(b.node as usize).copied().unwrap_or(Mat4::IDENTITY)
                    * Mat4::from_cols_array(&b.inverse_bind)
            })
            .collect()
    }

    /// Every triangle skinned with `skin` ([`Model::skin`]), with its mesh's material.
    pub fn posed(&self, skin: &[Mat4], mut emit: impl FnMut(u16, [Corner; 3])) {
        let normals: Vec<Mat3> = skin
            .iter()
            .map(|m| Mat3::from_mat4(*m).inverse().transpose())
            .collect();
        for mesh in &self.meshes {
            let corners: Vec<Corner> = mesh
                .vertices
                .iter()
                .map(|v| {
                    let (mut position, mut normal) = (Vec3::ZERO, Vec3::ZERO);
                    for (&b, &w) in v.bones.iter().zip(&v.weights) {
                        if w <= 0.0 {
                            continue;
                        }
                        let b = b as usize;
                        let (Some(m), Some(n)) = (skin.get(b), normals.get(b)) else {
                            continue;
                        };
                        position += m.transform_point3(Vec3::from(v.position)) * w;
                        normal += (*n * Vec3::from(v.normal)) * w;
                    }
                    Corner {
                        position,
                        normal: normal.try_normalize().unwrap_or(Vec3::Y),
                        uv: v.uv,
                    }
                })
                .collect();
            for t in mesh.indices.chunks_exact(3) {
                let at = |i: u32| corners.get(i as usize).copied();
                if let (Some(a), Some(b), Some(c)) = (at(t[0]), at(t[1]), at(t[2])) {
                    emit(mesh.material, [a, b, c]);
                }
            }
        }
    }
}

/// A channel's value at `t`: held, or blended between the keyframes around it.
fn sample(channel: &Channel, t: f32) -> Option<[f32; 4]> {
    let times = &channel.times;
    let values = &channel.values;
    let last = times.len().checked_sub(1)?;
    if t <= times[0] {
        return values.first().copied();
    }
    if t >= times[last] {
        return values.get(last).copied();
    }
    // The keyframe at or before t.
    let i = times.partition_point(|&k| k <= t).saturating_sub(1);
    let (a, b) = (*values.get(i)?, *values.get(i + 1)?);
    if channel.step {
        return Some(a);
    }
    let span = times[i + 1] - times[i];
    let f = if span > 0.0 {
        (t - times[i]) / span
    } else {
        0.0
    };
    Some(match channel.path {
        Path::Rotation => Quat::from_array(a)
            .normalize()
            .slerp(Quat::from_array(b).normalize(), f)
            .to_array(),
        Path::Translation | Path::Scale => {
            let v = glam::Vec4::from(a).lerp(glam::Vec4::from(b), f);
            v.to_array()
        }
    })
}
