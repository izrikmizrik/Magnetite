//! Server content (`horizon:content`, docs/design/server-content-delivery.md): the files a
//! server sends a Horizon client in the configuration phase (mods, its pack, models), by their
//! sha256, in pieces small enough for vanilla's payload limits. Everything crosses the one
//! game connection; a vanilla client never hears the channel.
//!
//! The server sends an [`Offer`]; the client answers [`Want`] with the hashes it lacks, the
//! server sends each as [`Chunk`]s in order (or [`Refused`]), and the client ends with
//! [`Ready`] or [`Declined`].
use crate::{
    Error, Result,
    buf::{Reader, Writer},
};

/// The custom payload channel, both ways, configuration phase only.
pub const CHANNEL: &str = "horizon:content";
/// This codec's version, first in an [`Offer`].
pub const VERSION: u32 = 1;
/// Files one offer may list at most.
pub const MAX_ITEMS: usize = 2048;
/// Hashes one [`Want`] may list at most: 512 * 33 bytes stays below the serverbound limit.
pub const MAX_WANT: usize = 512;
/// Bytes one [`Chunk`] carries at most: with its header, below the clientbound limit.
pub const MAX_CHUNK: usize = 512 * 1024;
/// A file's size at most (4 GiB): a larger one is refused before any byte is read.
pub const MAX_FILE: u64 = 4 << 30;
/// Characters in an item's name, a reason, at most.
pub const MAX_TEXT: usize = 256;

/// A file's sha256.
pub type Hash = [u8; 32];

/// What a file is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A resource pack (the server's own pack).
    Pack,
    /// A content `.hmod`: no code.
    ContentMod,
    /// A WebAssembly `.hmod`.
    WasmMod,
    /// A 3D model (`.glb`) or its textures, outside any pack.
    Model,
}

impl Kind {
    fn id(self) -> u8 {
        match self {
            Kind::Pack => 0,
            Kind::ContentMod => 1,
            Kind::WasmMod => 2,
            Kind::Model => 3,
        }
    }
    fn from_id(id: u8) -> Result<Self> {
        Ok(match id {
            0 => Kind::Pack,
            1 => Kind::ContentMod,
            2 => Kind::WasmMod,
            3 => Kind::Model,
            _ => return Err(Error::new(format!("server content: kind {id}"))),
        })
    }
}

/// One file of an [`Offer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub hash: Hash,
    pub size: u64,
    pub kind: Kind,
    /// What the player is shown: a mod's id and version, a pack's name.
    pub name: String,
    /// The client may not play here without it.
    pub required: bool,
}

/// The server's list of files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    /// The server's ed25519 public key, when it signs its offers.
    pub server_key: Option<[u8; 32]>,
    pub items: Vec<Item>,
    /// The signature of [`Offer::signed_bytes`] by `server_key`.
    pub signature: Option<[u8; 64]>,
}

impl Offer {
    /// The bytes the signature covers: the version and the items, as encoded.
    pub fn signed_bytes(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.varint(VERSION as i32);
        write_items(&mut w, &self.items);
        w.data
    }
    /// The sum of the items' sizes.
    pub fn total_size(&self) -> u64 {
        self.items.iter().map(|i| i.size).sum()
    }
}

/// One message on [`CHANNEL`] to the client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Clientbound {
    Offer(Offer),
    /// `data` of the file `hash`, starting at `offset`.
    Chunk {
        hash: Hash,
        offset: u64,
        data: Vec<u8>,
    },
    /// The server doesn't send `hash`.
    Refused {
        hash: Hash,
        reason: String,
    },
}

/// One message on [`CHANNEL`] to the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Serverbound {
    /// The files the client lacks.
    Want(Vec<Hash>),
    /// The client has every file it needs, checked.
    Ready,
    /// The player said no.
    Declined { reason: String },
}

fn write_items(w: &mut Writer, items: &[Item]) {
    w.varint(items.len() as i32);
    for item in items {
        w.bytes(&item.hash);
        w.varlong(item.size as i64);
        w.u8(item.kind.id());
        w.string(&item.name);
        w.bool(item.required);
    }
}

fn read_hash(r: &mut Reader) -> Result<Hash> {
    let mut hash = [0; 32];
    hash.copy_from_slice(r.bytes(32)?);
    Ok(hash)
}

fn read_size(r: &mut Reader) -> Result<u64> {
    let size = r.varlong()?;
    u64::try_from(size)
        .ok()
        .filter(|&s| s <= MAX_FILE)
        .ok_or_else(|| Error::new(format!("server content: a file of {size} bytes")))
}

fn finish<T>(r: &Reader, value: T) -> Result<T> {
    if r.remaining() > 0 {
        return Err(Error::new("server content: trailing bytes"));
    }
    Ok(value)
}

impl Clientbound {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::new();
        match self {
            Clientbound::Offer(offer) => {
                w.u8(0);
                w.varint(VERSION as i32);
                w.bool(offer.server_key.is_some());
                if let Some(key) = &offer.server_key {
                    w.bytes(key);
                }
                write_items(&mut w, &offer.items);
                w.bool(offer.signature.is_some());
                if let Some(signature) = &offer.signature {
                    w.bytes(signature);
                }
            }
            Clientbound::Chunk { hash, offset, data } => {
                w.u8(1);
                w.bytes(hash);
                w.varlong(*offset as i64);
                w.byte_array(data);
            }
            Clientbound::Refused { hash, reason } => {
                w.u8(2);
                w.bytes(hash);
                w.string(reason);
            }
        }
        w.data
    }

    /// A message; an error for an unknown version or one that breaks a cap.
    pub fn decode(data: &[u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        let message = match r.u8()? {
            0 => {
                let version = r.varint()?;
                if version != VERSION as i32 {
                    return Err(Error::new(format!("server content: version {version}")));
                }
                let server_key = if r.bool()? {
                    let mut key = [0; 32];
                    key.copy_from_slice(r.bytes(32)?);
                    Some(key)
                } else {
                    None
                };
                let count = r.count(MAX_ITEMS)?;
                let mut items = Vec::with_capacity(count);
                for _ in 0..count {
                    let hash = read_hash(&mut r)?;
                    if items.iter().any(|i: &Item| i.hash == hash) {
                        return Err(Error::new("server content: a file offered twice"));
                    }
                    items.push(Item {
                        hash,
                        size: read_size(&mut r)?,
                        kind: Kind::from_id(r.u8()?)?,
                        name: r.string(MAX_TEXT)?,
                        required: r.bool()?,
                    });
                }
                let signature = if r.bool()? {
                    let mut signature = [0; 64];
                    signature.copy_from_slice(r.bytes(64)?);
                    Some(signature)
                } else {
                    None
                };
                Clientbound::Offer(Offer {
                    server_key,
                    items,
                    signature,
                })
            }
            1 => Clientbound::Chunk {
                hash: read_hash(&mut r)?,
                offset: read_size(&mut r)?,
                data: r.byte_array(MAX_CHUNK)?,
            },
            2 => Clientbound::Refused {
                hash: read_hash(&mut r)?,
                reason: r.string(MAX_TEXT)?,
            },
            id => return Err(Error::new(format!("server content: message {id}"))),
        };
        finish(&r, message)
    }
}

impl Serverbound {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::new();
        match self {
            Serverbound::Want(hashes) => {
                w.u8(0);
                w.varint(hashes.len() as i32);
                for hash in hashes {
                    w.bytes(hash);
                }
            }
            Serverbound::Ready => w.u8(1),
            Serverbound::Declined { reason } => {
                w.u8(2);
                w.string(reason);
            }
        }
        w.data
    }

    pub fn decode(data: &[u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        let message = match r.u8()? {
            0 => {
                let count = r.count(MAX_WANT)?;
                Serverbound::Want(
                    (0..count)
                        .map(|_| read_hash(&mut r))
                        .collect::<Result<_>>()?,
                )
            }
            1 => Serverbound::Ready,
            2 => Serverbound::Declined {
                reason: r.string(MAX_TEXT)?,
            },
            id => return Err(Error::new(format!("server content: message {id}"))),
        };
        finish(&r, message)
    }
}

/// The `horizon` field of a server's status answer: what joining asks of a client before it
/// connects. A vanilla client skips the field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StatusSummary {
    /// Required mods.
    pub mods: u32,
    /// Bytes of every required file together.
    pub download: u64,
}

impl StatusSummary {
    /// The field's name in the status JSON.
    pub const FIELD: &'static str = "horizon";

    /// What an offer asks of a client.
    pub fn of(offer: &Offer) -> Self {
        let required = offer.items.iter().filter(|i| i.required);
        StatusSummary {
            mods: required
                .clone()
                .filter(|i| matches!(i.kind, Kind::ContentMod | Kind::WasmMod))
                .count() as u32,
            download: required.map(|i| i.size).sum(),
        }
    }

    /// The field's value.
    pub fn to_json(self) -> serde_json::Value {
        serde_json::json!({ "content": VERSION, "mods": self.mods, "download": self.download })
    }

    /// The field from a whole status answer; `None` for a server without it, or of another version.
    pub fn from_status(status: &serde_json::Value) -> Option<Self> {
        let field = status.get(Self::FIELD)?;
        if field.get("content")?.as_u64()? != u64::from(VERSION) {
            return None;
        }
        Some(StatusSummary {
            mods: u32::try_from(field.get("mods")?.as_u64()?).ok()?,
            download: field.get("download")?.as_u64()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer() -> Offer {
        Offer {
            server_key: Some([7; 32]),
            items: vec![
                Item {
                    hash: [1; 32],
                    size: 10,
                    kind: Kind::WasmMod,
                    name: "minimap 1.0".into(),
                    required: true,
                },
                Item {
                    hash: [2; 32],
                    size: 3_000_000,
                    kind: Kind::Pack,
                    name: "Сервер".into(),
                    required: true,
                },
                Item {
                    hash: [3; 32],
                    size: 5,
                    kind: Kind::ContentMod,
                    name: "extra".into(),
                    required: false,
                },
            ],
            signature: Some([9; 64]),
        }
    }

    #[test]
    fn messages_survive_the_wire() {
        for message in [
            Clientbound::Offer(offer()),
            Clientbound::Chunk {
                hash: [4; 32],
                offset: 1 << 20,
                data: vec![0xab; MAX_CHUNK],
            },
            Clientbound::Refused {
                hash: [5; 32],
                reason: "gone".into(),
            },
        ] {
            let bytes = message.encode();
            assert!(bytes.len() <= crate::packets::custom_payload::CLIENTBOUND_LIMIT);
            assert_eq!(Clientbound::decode(&bytes).unwrap(), message);
        }
        for message in [
            Serverbound::Want(vec![[6; 32]; MAX_WANT]),
            Serverbound::Ready,
            Serverbound::Declined {
                reason: "no".into(),
            },
        ] {
            let bytes = message.encode();
            assert!(bytes.len() <= crate::packets::custom_payload::SERVERBOUND_LIMIT);
            assert_eq!(Serverbound::decode(&bytes).unwrap(), message);
        }
    }

    #[test]
    fn caps_and_garbage_are_refused() {
        let chunk = Clientbound::Chunk {
            hash: [4; 32],
            offset: 0,
            data: vec![0; MAX_CHUNK + 1],
        };
        assert!(Clientbound::decode(&chunk.encode()).is_err());
        let want = Serverbound::Want(vec![[6; 32]; MAX_WANT + 1]);
        assert!(Serverbound::decode(&want.encode()).is_err());
        let mut twice = offer();
        twice.items[1].hash = twice.items[0].hash;
        assert!(Clientbound::decode(&Clientbound::Offer(twice).encode()).is_err());
        let mut huge = offer();
        huge.items[0].size = MAX_FILE + 1;
        assert!(Clientbound::decode(&Clientbound::Offer(huge).encode()).is_err());
        let mut trailing = Serverbound::Ready.encode();
        trailing.push(0);
        assert!(Serverbound::decode(&trailing).is_err());
        assert!(Clientbound::decode(&[9]).is_err());
    }

    #[test]
    fn the_signature_covers_the_items_not_the_key() {
        let mut other = offer();
        other.server_key = None;
        other.signature = None;
        assert_eq!(offer().signed_bytes(), other.signed_bytes());
        other.items[0].required = false;
        assert_ne!(offer().signed_bytes(), other.signed_bytes());
    }

    #[test]
    fn the_status_field_counts_required_files_only() {
        let summary = StatusSummary::of(&offer());
        assert_eq!(
            summary,
            StatusSummary {
                mods: 1,
                download: 3_000_010
            }
        );
        let status = serde_json::json!({
            "version": {"name": "26.3", "protocol": 777},
            "horizon": summary.to_json(),
        });
        assert_eq!(StatusSummary::from_status(&status), Some(summary));
        assert_eq!(
            StatusSummary::from_status(&serde_json::json!({"version": {}})),
            None
        );
        let other_version =
            serde_json::json!({"horizon": {"content": 99, "mods": 1, "download": 1}});
        assert_eq!(StatusSummary::from_status(&other_version), None);
    }
}
