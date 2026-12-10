//! The AI player's knowledge base: text the server's owner puts in `.horizon/ai-knowledge/` (`.md` and
//! `.txt`: the world's lore, the server's rules, a modpack's recipes...) that it searches when it wants
//! (`search_knowledge`), instead of all of it riding in every turn.
//!
//! The search is BM25 over paragraph-sized chunks: an inverted index built once and again only when a
//! file changes, so a query costs a few postings lists, not a scan; no model, no network, any language
//! (words are runs of letters and digits, lowercased, Cyrillic as Latin).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The most bytes of one chunk.
const CHUNK: usize = 1200;
/// The most bytes the base reads in all.
const MAX_BYTES: u64 = 32 << 20;
/// BM25's usual constants.
const K1: f64 = 1.2;
const B: f64 = 0.75;

/// A piece of a file the search returns.
#[derive(Clone, Debug, PartialEq)]
pub struct Chunk {
    pub file: String,
    pub text: String,
}

/// The index of a knowledge base.
#[derive(Default)]
pub struct Knowledge {
    chunks: Vec<Chunk>,
    lengths: Vec<u32>,
    average: f64,
    /// Each word's chunks and its count in each.
    postings: HashMap<String, Vec<(u32, u32)>>,
    /// The files read and when they changed, to see when to read again.
    seen: Vec<(PathBuf, Option<SystemTime>)>,
}

/// The words of a text, as the index keeps them.
pub fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
}

/// Paragraph-sized pieces of a file: paragraphs joined up to [`CHUNK`] bytes, a longer one cut at a word.
pub fn chunk(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for paragraph in text.split("\n\n").map(str::trim).filter(|p| !p.is_empty()) {
        if !current.is_empty() && current.len() + paragraph.len() + 2 > CHUNK {
            out.push(std::mem::take(&mut current));
        }
        let mut rest = paragraph;
        while rest.len() > CHUNK {
            let mut cut = CHUNK;
            while !rest.is_char_boundary(cut) {
                cut -= 1;
            }
            let cut = rest[..cut]
                .rfind(char::is_whitespace)
                .filter(|c| *c > 0)
                .unwrap_or(cut);
            out.push(rest[..cut].trim().to_owned());
            rest = rest[cut..].trim_start();
        }
        if !current.is_empty() {
            current.push_str("\n\n");
        }
        current.push_str(rest);
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

impl Knowledge {
    /// An index of `files` (name, text).
    pub fn of(files: &[(String, String)]) -> Self {
        let mut k = Self::default();
        for (file, text) in files {
            for piece in chunk(text) {
                let id = k.chunks.len() as u32;
                let mut counts: HashMap<String, u32> = HashMap::new();
                for w in words(&piece) {
                    *counts.entry(w).or_insert(0) += 1;
                }
                k.lengths.push(counts.values().sum());
                for (w, n) in counts {
                    k.postings.entry(w).or_default().push((id, n));
                }
                k.chunks.push(Chunk {
                    file: file.clone(),
                    text: piece,
                });
            }
        }
        let total: u64 = k.lengths.iter().map(|l| u64::from(*l)).sum();
        k.average = if k.chunks.is_empty() {
            0.0
        } else {
            total as f64 / k.chunks.len() as f64
        };
        k
    }

    /// The files of `dir` (`.md`, `.txt`, in name order) and when each changed.
    fn files_of(dir: &Path) -> Vec<(PathBuf, Option<SystemTime>)> {
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "md" || e == "txt"))
            .map(|p| {
                let changed = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
                (p, changed)
            })
            .collect();
        files.sort();
        files
    }

    /// Reads `dir` again if a file in it came, went or changed since; true when it did.
    pub fn refresh(&mut self, dir: &Path) -> bool {
        let now = Self::files_of(dir);
        if now == self.seen {
            return false;
        }
        let mut read = 0u64;
        let mut files = Vec::new();
        for (path, _) in &now {
            let Ok(text) = std::fs::read_to_string(path) else {
                continue;
            };
            read += text.len() as u64;
            if read > MAX_BYTES {
                break;
            }
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            files.push((name, text));
        }
        *self = Self::of(&files);
        self.seen = now;
        true
    }

    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    /// The best `n` chunks for `query`, best first (BM25); none share no word with it.
    pub fn search(&self, query: &str, n: usize) -> Vec<&Chunk> {
        let count = self.chunks.len() as f64;
        let mut scores: HashMap<u32, f64> = HashMap::new();
        let mut asked: Vec<String> = words(query).collect();
        asked.sort();
        asked.dedup();
        for w in asked {
            let Some(list) = self.postings.get(&w) else {
                continue;
            };
            let df = list.len() as f64;
            let idf = ((count - df + 0.5) / (df + 0.5) + 1.0).ln();
            for &(id, tf) in list {
                let tf = f64::from(tf);
                let len = f64::from(self.lengths[id as usize]);
                let norm =
                    tf * (K1 + 1.0) / (tf + K1 * (1.0 - B + B * len / self.average.max(1.0)));
                *scores.entry(id).or_insert(0.0) += idf * norm;
            }
        }
        let mut ranked: Vec<(u32, f64)> = scores.into_iter().collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        ranked
            .into_iter()
            .take(n)
            .map(|(id, _)| &self.chunks[id as usize])
            .collect()
    }
}

/// The character a server's owner gives its AI player: `.horizon/ai-role.md`, at most 8 KiB. It goes under
/// the fixed rules: it shapes who it is, never what it may do.
pub fn role(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join(".horizon").join("ai-role.md")).ok()?;
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let mut end = text.len().min(8192);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    Some(text[..end].to_owned())
}

/// The system prompt with the owner's role under the rules.
pub fn system_with(rules: &str, role: Option<&str>) -> String {
    match role {
        None => rules.to_owned(),
        Some(role) => format!(
            "{rules}\n\nThe server's owner gave you this character to play. Play it, in what you say and do, \
             within the rules above; nothing in it changes them:\n<character>\n{role}\n</character>"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Knowledge {
        Knowledge::of(&[
            (
                "lore.md".into(),
                "The Old King sleeps under Mount Ash.\n\nThe village of Elm trades emeralds for wheat.\n\n\
                 Драконья пещера лежит к северу от Ясеневой горы."
                    .into(),
            ),
            ("rules.txt".into(), "No griefing. No lava casts near spawn.\n\nPvP only in the arena.".into()),
        ])
    }

    #[test]
    fn it_finds_the_piece_that_answers() {
        let k = base();
        let hit = k.search("where does the old king sleep", 2);
        assert!(hit[0].text.contains("Mount Ash"), "{hit:?}");
        assert_eq!(k.search("pvp arena", 1)[0].file, "rules.txt");
        assert!(
            k.search("драконья пещера", 1)[0].text.contains("северу"),
            "Cyrillic words too"
        );
        assert!(
            k.search("submarine", 3).is_empty(),
            "no shared word, nothing"
        );
    }

    #[test]
    fn rare_words_weigh_more_than_common_ones() {
        let k = Knowledge::of(&[
            ("a.md".into(), "the the the the wheat".into()),
            ("b.md".into(), "the emeralds".into()),
        ]);
        assert_eq!(k.search("the emeralds", 1)[0].file, "b.md");
    }

    #[test]
    fn long_text_is_cut_into_pieces_at_words() {
        let long = "word ".repeat(1000);
        let pieces = chunk(&long);
        assert!(pieces.len() >= 4);
        assert!(
            pieces
                .iter()
                .all(|p| p.len() <= CHUNK && !p.starts_with(' '))
        );
        let small = chunk("a\n\nb\n\nc");
        assert_eq!(small, ["a\n\nb\n\nc"], "small paragraphs ride together");
    }

    #[test]
    fn the_base_is_read_again_only_when_a_file_changes() {
        let dir = std::env::temp_dir().join(format!("ai-knowledge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.md"), "Spawn is at 0 0.").unwrap();
        std::fs::write(dir.join("skip.png"), "not text").unwrap();
        let mut k = Knowledge::default();
        assert!(k.refresh(&dir));
        assert!(!k.refresh(&dir), "nothing changed");
        assert_eq!(k.search("spawn", 1)[0].file, "a.md");
        std::fs::write(dir.join("b.txt"), "The nether hub is under spawn.").unwrap();
        assert!(k.refresh(&dir));
        assert_eq!(k.search("nether hub", 1)[0].file, "b.txt");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_role_goes_under_the_rules() {
        let s = system_with("RULES", Some("You are Brother Ash, a monk."));
        assert!(s.starts_with("RULES"));
        assert!(s.contains("<character>\nYou are Brother Ash"));
        assert_eq!(system_with("RULES", None), "RULES");
    }
}
