//! Which compiled density samplers a dimension's terrain density uses, and how
//! often: what a GPU evaluator of `final_density` has to cover.
//!
//! density_inventory <client resource dir> [--seed S]
//!
//! Counts the type names in the compiled sampler tree's debug form (each
//! shared sampler as often as it is reached).
use horizon_world::worldgen::generator::{GeneratorData, OverworldGenerator};
use std::{collections::BTreeMap, path::PathBuf};

type Error = Box<dyn std::error::Error + Send + Sync>;

fn main() -> Result<(), Error> {
    let mut args = std::env::args().skip(1);
    let resources = PathBuf::from(args.next().ok_or("usage: density_inventory <resources>")?);
    let mut seed = 12345i64;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--seed" => seed = args.next().ok_or("--seed S")?.parse()?,
            _ => return Err(format!("unknown argument {arg}").into()),
        }
    }
    let registry = Box::leak(Box::new(horizon_world::level::data::load_registry(
        &resources,
    )?));
    let data = GeneratorData::load(&resources.join("worldgen"), registry)?;
    for dimension in [
        "minecraft:overworld",
        "minecraft:the_nether",
        "minecraft:the_end",
    ] {
        let generator =
            OverworldGenerator::for_dimension(data.clone(), seed, "minecraft:normal", dimension)?;
        let text = format!("{:?}", generator.final_density());
        let mut counts = BTreeMap::<String, usize>::new();
        // Type names: an identifier starting upper case right before `{` or `(`.
        let bytes = text.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i].is_ascii_uppercase() && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric()) {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                if text[i..].starts_with(" {") || text[i..].starts_with('(') {
                    *counts.entry(text[start..i].to_string()).or_default() += 1;
                }
            } else {
                i += 1;
            }
        }
        println!("{dimension}: {} bytes of debug text", text.len());
        for (name, count) in counts {
            println!("  {count:6}  {name}");
        }
    }
    Ok(())
}
