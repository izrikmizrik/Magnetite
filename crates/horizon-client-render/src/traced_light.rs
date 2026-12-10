//! The traced light a Horizon server sends (`horizon:traced_light`, design §8.5): its wire format, and what a
//! client keeps of it for the mesher, which raises a cell's block light to it where it is brighter than
//! vanilla's (the server works it out; this side only shows it). Nothing received, nothing changes.

/// Cells in a section.
pub const SECTION: usize = 16 * 16 * 16;

/// A section's traced light for the wire (`horizon:traced_light`): 4 bits of level a cell (2 KiB), then a
/// palette of up to 16 tints (a count byte, 3 bytes each) and a 4-bit palette index a cell (2 KiB). Tints
/// are kept as the most common of them, every other going to the nearest kept one: the tint is a hint of
/// colour, not a picture.
pub fn pack_section(levels: &[u8], tints: &[[u8; 3]]) -> Vec<u8> {
    assert_eq!(levels.len(), SECTION);
    assert_eq!(tints.len(), SECTION);
    let mut out = Vec::with_capacity(SECTION + 1 + 48);
    for pair in levels.chunks_exact(2) {
        out.push((pair[0].min(15)) | (pair[1].min(15) << 4));
    }
    // The 16 most common tints, ties to the smaller colour, so the bytes repeat.
    let mut counts: std::collections::HashMap<[u8; 3], u32> = std::collections::HashMap::new();
    for t in tints {
        *counts.entry(*t).or_default() += 1;
    }
    let mut common: Vec<([u8; 3], u32)> = counts.into_iter().collect();
    common.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let palette: Vec<[u8; 3]> = common.iter().take(16).map(|c| c.0).collect();
    out.push(palette.len() as u8);
    for c in &palette {
        out.extend_from_slice(c);
    }
    let nearest = |t: [u8; 3]| -> u8 {
        let d = |c: &[u8; 3]| {
            (0..3)
                .map(|k| (i32::from(c[k]) - i32::from(t[k])).pow(2))
                .sum::<i32>()
        };
        (0..palette.len())
            .min_by_key(|&i| d(&palette[i]))
            .unwrap_or(0) as u8
    };
    for pair in tints.chunks_exact(2) {
        out.push(nearest(pair[0]) | (nearest(pair[1]) << 4));
    }
    out
}

/// A section's levels and tints from [`pack_section`]'s bytes, or None for bytes that aren't one.
pub fn unpack_section(bytes: &[u8]) -> Option<(Vec<u8>, Vec<[u8; 3]>)> {
    let half = SECTION / 2;
    let (levels, rest) = bytes.split_at_checked(half)?;
    let (&n, rest) = rest.split_first()?;
    let (palette, indices) = rest.split_at_checked(usize::from(n) * 3)?;
    if indices.len() != half || n > 16 {
        return None;
    }
    let palette: Vec<[u8; 3]> = palette
        .chunks_exact(3)
        .map(|c| [c[0], c[1], c[2]])
        .collect();
    let levels = levels.iter().flat_map(|b| [b & 15, b >> 4]).collect();
    let tint = |i: u8| palette.get(usize::from(i)).copied().unwrap_or([255; 3]);
    let tints = indices
        .iter()
        .flat_map(|b| [tint(b & 15), tint(b >> 4)])
        .collect();
    Some((levels, tints))
}

/// The channel a Horizon server sends a section's traced light on, to Horizon clients only.
pub const CHANNEL: &str = "horizon:traced_light";

/// A section's light for [`CHANNEL`]: revision 1, the section's x, y, z (as chunk sections count), its
/// [`pack_section`] bytes; or, with no bytes after the place, the section has none any more.
pub fn encode(section: [i32; 3], packed: Option<&[u8]>) -> Vec<u8> {
    let mut out = Vec::with_capacity(13 + packed.map_or(0, <[u8]>::len));
    out.push(1);
    for v in section {
        out.extend_from_slice(&v.to_be_bytes());
    }
    if let Some(p) = packed {
        out.extend_from_slice(p);
    }
    out
}

/// [`encode`]'s section and its levels and tints (None: it has none any more); None for bytes of another
/// revision or no section.
pub fn decode(data: &[u8]) -> Option<([i32; 3], Option<(Vec<u8>, Vec<[u8; 3]>)>)> {
    if data.first() != Some(&1) || data.len() < 13 {
        return None;
    }
    let at = |i: usize| i32::from_be_bytes(data[1 + i * 4..5 + i * 4].try_into().expect("4 bytes"));
    let section = [at(0), at(1), at(2)];
    if data.len() == 13 {
        return Some((section, None));
    }
    Some((section, Some(unpack_section(&data[13..])?)))
}

/// What a client keeps of the traced light its server sent: each section's levels and tints, for the
/// renderer to read. Empty when the server sends none (vanilla's light alone, as always).
#[derive(Default)]
pub struct Received {
    pub sections: std::collections::HashMap<[i32; 3], (Vec<u8>, Vec<[u8; 3]>)>,
    /// Bumped on every change, so a renderer knows to upload again.
    pub generation: u64,
}

/// The client's received traced light.
pub static RECEIVED: std::sync::LazyLock<std::sync::Mutex<Received>> =
    std::sync::LazyLock::new(Default::default);

/// How far (in sections, each way) from the newest section received the others are kept: the server sends
/// those within one of its player, so the player is within one of the newest and what is past three is
/// behind it (the server forgets those too, and sends them again on the way back).
const KEEP: i32 = 3;

/// Takes in a [`CHANNEL`] payload: the sections whose light changed (the one sent, and any dropped as too
/// far behind), to mesh again; none for a payload that isn't one.
pub fn receive(data: &[u8]) -> Vec<[i32; 3]> {
    let Some((section, light)) = decode(data) else {
        return Vec::new();
    };
    let mut r = RECEIVED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut changed = vec![section];
    match light {
        Some(l) => {
            r.sections.insert(section, l);
        }
        None => {
            r.sections.remove(&section);
        }
    }
    r.sections.retain(|k, _| {
        let near = (0..3).all(|i| (k[i] - section[i]).abs() <= KEEP);
        if !near {
            changed.push(*k);
        }
        near
    });
    r.generation += 1;
    changed
}

/// Forgets every section received (a new server, or a new world): their meshes go back to vanilla's light
/// when next meshed.
pub fn clear() -> Vec<[i32; 3]> {
    let mut r = RECEIVED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    r.generation += 1;
    r.sections.drain().map(|(k, _)| k).collect()
}

/// A cell's received traced light: its level and tint, if its section has any.
pub fn received_at(p: [i32; 3]) -> Option<(u8, [u8; 3])> {
    let r = RECEIVED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (levels, tints) = r.sections.get(&[p[0] >> 4, p[1] >> 4, p[2] >> 4])?;
    let i = (p[0] & 15) as usize + 16 * ((p[2] & 15) as usize + 16 * (p[1] & 15) as usize);
    Some((levels[i], tints[i]))
}

/// Raises the block light of a padded section's cells (`light`: sky << 4 | block, `cell` gives each one's
/// world position) to the traced light received for them, where it is brighter, and fills `tint` with
/// their tint there (white elsewhere). Cheap when nothing was received: `tint` is left empty.
pub fn raise(light: &mut [u8], tint: &mut Vec<[u8; 3]>, cell: impl Fn(usize) -> [i32; 3]) {
    let r = RECEIVED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if r.sections.is_empty() {
        return;
    }
    let len = light.len();
    let mut last: Option<([i32; 3], Option<&(Vec<u8>, Vec<[u8; 3]>)>)> = None;
    for (i, l) in light.iter_mut().enumerate() {
        let p = cell(i);
        let key = [p[0] >> 4, p[1] >> 4, p[2] >> 4];
        let section = match last {
            Some((k, s)) if k == key => s,
            _ => {
                let s = r.sections.get(&key);
                last = Some((key, s));
                s
            }
        };
        let Some((levels, tints)) = section else {
            continue;
        };
        let j = (p[0] & 15) as usize + 16 * ((p[2] & 15) as usize + 16 * (p[1] & 15) as usize);
        let traced = levels[j].min(15);
        if traced > *l & 15 {
            *l = (*l & 0xF0) | traced;
            if tint.is_empty() {
                tint.resize(len, [255; 3]);
            }
            tint[i] = tints[j];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn received_light_raises_only_where_brighter() {
        let mut levels = vec![0u8; SECTION];
        // Cell (1, 0, 0) of section (-40, -3, 9) at level 12.
        levels[1] = 12;
        let tints = vec![[255, 90, 60]; SECTION];
        assert_eq!(
            receive(&encode([-40, -3, 9], Some(&pack_section(&levels, &tints)))),
            vec![[-40, -3, 9]]
        );
        // Three cells: sky 15 and block 2 at (1, 0, 0), block 14 at (2, 0, 0), one in no section sent.
        let mut light = vec![0xF2u8, 0x0E, 0x00];
        let at = [[-640 + 1, -48, 144], [-640 + 2, -48, 144], [5000, 0, 0]];
        let mut tint = Vec::new();
        raise(&mut light, &mut tint, |i| at[i]);
        assert_eq!(light, vec![0xFC, 0x0E, 0x00]);
        // Tinted where raised, white where vanilla's is brighter or nothing was sent.
        assert_eq!(tint, vec![[255, 90, 60], [255; 3], [255; 3]]);
        // One far away: the first is dropped as behind.
        let far = receive(&encode([-40, -3, 20], Some(&pack_section(&levels, &tints))));
        assert_eq!(far, vec![[-40, -3, 20], [-40, -3, 9]]);
        assert!(receive(&[2, 0]).is_empty());
        clear();
    }
}
