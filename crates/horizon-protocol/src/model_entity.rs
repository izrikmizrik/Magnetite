//! A server's 3D model on an entity (docs/design/server-content-delivery.md §5): the model,
//! one of the files the server sent over `horizon:content` and named there, drawn on an entity
//! in place of (or over) its own, with an animation playing. Sent in play, Horizon clients only.
//!
//! A payload is a varint kind. Show (0): the entity's id as a varint, the model's name, a bool
//! and the animation's name when there is one, whether the animation loops, whether the
//! entity's own model is hidden, the scale as a float and the offset as three floats (blocks,
//! in the entity's turned space). Hide (1): the entity's id. Animate (2): the entity's id, a
//! bool and the animation's name when there is one, and whether it loops.
use crate::{
    Error, Result,
    buf::{Reader, Writer},
};

/// The custom payload channel.
pub const CHANNEL: &str = "horizon:model_entity";
/// The longest model or animation name.
pub const MAX_NAME: usize = 256;

/// How a model sits on its entity.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub entity: i32,
    /// The name the server gave the file in its content offer.
    pub model: String,
    pub animation: Option<String>,
    /// Played once and held at its end otherwise.
    pub looped: bool,
    /// The entity's own model is not drawn.
    pub replaces: bool,
    pub scale: f32,
    pub offset: [f32; 3],
}

#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    Show(Shown),
    Hide(i32),
    /// Starts another animation (or none) from its beginning.
    Animate {
        entity: i32,
        animation: Option<String>,
        looped: bool,
    },
}

fn name(w: &mut Writer, name: &Option<String>) {
    w.bool(name.is_some());
    if let Some(name) = name {
        w.string(name);
    }
}
fn read_name(r: &mut Reader<'_>) -> Result<Option<String>> {
    Ok(if r.bool()? {
        Some(r.string(MAX_NAME)?)
    } else {
        None
    })
}

impl Message {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::new();
        match self {
            Self::Show(s) => {
                w.varint(0);
                w.varint(s.entity);
                w.string(&s.model);
                name(&mut w, &s.animation);
                w.bool(s.looped);
                w.bool(s.replaces);
                w.f32(s.scale);
                for v in s.offset {
                    w.f32(v);
                }
            }
            Self::Hide(entity) => {
                w.varint(1);
                w.varint(*entity);
            }
            Self::Animate {
                entity,
                animation,
                looped,
            } => {
                w.varint(2);
                w.varint(*entity);
                name(&mut w, animation);
                w.bool(*looped);
            }
        }
        w.data
    }

    pub fn decode(data: &[u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        let message = match r.varint()? {
            0 => {
                let entity = r.varint()?;
                let model = r.string(MAX_NAME)?;
                let animation = read_name(&mut r)?;
                let looped = r.bool()?;
                let replaces = r.bool()?;
                let scale = r.f32()?;
                let offset = [r.f32()?, r.f32()?, r.f32()?];
                if !(scale.is_finite() && scale > 0.0 && scale <= 64.0)
                    || offset.iter().any(|v| !v.is_finite() || v.abs() > 64.0)
                {
                    return Err(Error::new("a model's scale or offset is out of range"));
                }
                Self::Show(Shown {
                    entity,
                    model,
                    animation,
                    looped,
                    replaces,
                    scale,
                    offset,
                })
            }
            1 => Self::Hide(r.varint()?),
            2 => Self::Animate {
                entity: r.varint()?,
                animation: read_name(&mut r)?,
                looped: r.bool()?,
            },
            kind => return Err(Error::new(format!("unknown model message {kind}"))),
        };
        if r.remaining() != 0 {
            return Err(Error::new("bytes after a model message"));
        }
        Ok(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip_and_bad_ones_are_refused() {
        let show = Message::Show(Shown {
            entity: 42,
            model: "dragon.glb".into(),
            animation: Some("fly".into()),
            looped: true,
            replaces: true,
            scale: 1.5,
            offset: [0.0, 0.25, 0.0],
        });
        for m in [
            show.clone(),
            Message::Hide(42),
            Message::Animate {
                entity: 7,
                animation: None,
                looped: false,
            },
        ] {
            assert_eq!(Message::decode(&m.encode()).unwrap(), m);
        }
        let Message::Show(mut huge) = show else {
            unreachable!()
        };
        huge.scale = f32::NAN;
        assert!(Message::decode(&Message::Show(huge).encode()).is_err());
        assert!(Message::decode(&[9]).is_err());
        let mut extra = Message::Hide(1).encode();
        extra.push(0);
        assert!(Message::decode(&extra).is_err());
    }
}
