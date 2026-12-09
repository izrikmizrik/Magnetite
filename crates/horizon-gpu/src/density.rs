//! Density graphs on the GPU (stage 5b): a compiled sampler graph
//! (horizon-core's exported samplers) turned into instruction streams that
//! kernels/density.hip runs per point, bit for bit with the graph's CPU
//! `sample_volume`.
//!
//! The main stream gives the graph's value at each block of the volumes.
//! Each interpolated sampler becomes a slot: its input compiled as its own
//! stream over the cell lattice, then interpolated to the blocks by a second
//! kernel the same way the CPU's whole-cell path does; the main stream reads
//! the slot. A graph with a sampler the kernels do not have (or a context
//! binding world fields or blending) is not compiled: it stays on the CPU.
use crate::{
    GpuError,
    hip::{Buffer, Hip, Module},
};
use horizon_core::{
    density::{
        BinaryOp, CubicSpline, DensitySampler, Exported, ExportedNoise, ExportedValue, SliceAxes,
        TilingMode, UnaryOp, export_noise,
    },
    noise::{Noise, PerlinNoise},
};
use std::{collections::HashMap, ffi::c_void, sync::Arc};

/// The HIP code objects built from kernels/density.hip (empty without a HIP SDK).
static HIP_DENSITY: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/density.hipfb"));

/// Limits of the kernel (density.hip's MAX_REGS, MAX_POSITIONS, the spline's coordinates).
const MAX_REGS: usize = 128;
const MAX_POSITIONS: usize = 8;
const MAX_SPLINE_COORDINATES: usize = 32;

// Instruction kinds, as density.hip numbers them.
const OP_CONST: i32 = 0;
const OP_GRADIENT: i32 = 1;
const OP_UNARY: i32 = 2;
const OP_BINARY: i32 = 3;
const OP_LERP: i32 = 4;
const OP_RANGE: i32 = 5;
const OP_ISELECT: i32 = 6;
const OP_NOISE: i32 = 7;
const OP_SHIFTB: i32 = 8;
const OP_SHIFTED: i32 = 9;
const OP_SPLINE: i32 = 10;
const OP_INTERP: i32 = 11;

/// One instruction, laid out as density.hip's `Instr`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct Instr {
    op: i32,
    pos: i32,
    out: i32,
    a: i32,
    b: i32,
    c: i32,
    d: i32,
    e: i32,
    f: [f32; 4],
    g: [f64; 2],
}

/// Fixed coordinates of a position variant (a slice), as density.hip's `Position`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct Position {
    mask: i32,
    x: i32,
    y: i32,
    z: i32,
}

/// One Perlin layer, as density.hip's `Layer`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct Layer {
    offsets: [f64; 3],
    frequency: f64,
    smear: f64,
    amplitude: f32,
    smeared: i32,
    perm: i32,
    pad: i32,
}

/// Why a graph stays on the CPU.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unsupported(pub String);

impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "not on the GPU: {}", self.0)
    }
}

fn unsupported<T>(why: impl Into<String>) -> Result<T, Unsupported> {
    Err(Unsupported(why.into()))
}

/// An operand-level instruction before register allocation: operands are
/// value numbers of the same stream.
#[derive(Clone, Debug)]
struct Op {
    instr: Instr,
    /// Value numbers read from registers, with where each goes: a field of
    /// `instr` or a slot of `data` written at render time.
    reads: Vec<(usize, Operand)>,
    /// For ISELECT and SPLINE: data words written at render time, whose
    /// operand slots `Operand::Data` index into.
    data: Vec<u32>,
}

#[derive(Clone, Copy, Debug)]
enum Operand {
    A,
    B,
    C,
    D,
    E,
    Data(usize),
}

/// One instruction stream: the main one or a slot's lattice.
#[derive(Clone, Debug, Default)]
struct Stream {
    ops: Vec<Op>,
    /// (sampler address, position) → value number.
    memo: HashMap<(usize, usize), usize>,
}

/// A stream after register allocation.
#[derive(Clone, Debug, Default)]
struct Code {
    instrs: Vec<Instr>,
    root: i32,
}

#[derive(Clone, Debug)]
struct Slot {
    code: Code,
    cell: [i32; 3],
    inverse: [f32; 3],
}

/// A density graph compiled for density.hip.
#[derive(Clone, Debug)]
pub struct DensityProgram {
    main: Code,
    slots: Vec<Slot>,
    positions: Vec<Position>,
    data: Vec<u32>,
    layers: Vec<Layer>,
    perms: Vec<u8>,
}

impl DensityProgram {
    /// Compiles `sampler`'s graph, or says which part keeps it on the CPU.
    /// The program gives the graph's `sample_volume` values in a context
    /// that binds no world field and blends nothing.
    pub fn compile(sampler: &Arc<dyn DensitySampler>) -> Result<Self, Unsupported> {
        let mut compiler = Compiler {
            positions: vec![Position::default()],
            ..Compiler::default()
        };
        let mut main = Stream::default();
        let root = compiler.value(&mut main, sampler, 0, None)?;
        let main = render(main, root, &mut compiler.data)?;
        let slots = std::mem::take(&mut compiler.slots);
        let mut rendered = Vec::with_capacity(slots.len());
        for (stream, root, cell, inverse) in slots {
            rendered.push(Slot {
                code: render(stream, root, &mut compiler.data)?,
                cell,
                inverse,
            });
        }
        if compiler.positions.len() > MAX_POSITIONS {
            return unsupported(format!("{} slice positions", compiler.positions.len()));
        }
        Ok(Self {
            main,
            slots: rendered,
            positions: compiler.positions,
            data: compiler.data,
            layers: compiler.layers,
            perms: compiler.perms,
        })
    }

    /// Instructions over every stream, for reports.
    pub fn instruction_count(&self) -> usize {
        self.main.instrs.len()
            + self
                .slots
                .iter()
                .map(|slot| slot.code.instrs.len())
                .sum::<usize>()
    }
    /// Interpolated samplers (lattice streams).
    pub fn slot_count(&self) -> usize {
        self.slots.len()
    }
    /// Perlin layers over every noise.
    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    /// Whether volumes of `sizes` at `origin` meet the kernels' conditions:
    /// aligned to every interpolated sampler's cells, whole cells in X and Z.
    // `is_multiple_of` needs Rust 1.87, above the 1.85 MSRV.
    #[allow(clippy::manual_is_multiple_of)]
    pub fn accepts(&self, origin: [i32; 3], sizes: [usize; 3]) -> bool {
        self.slots.iter().all(|slot| {
            (0..3).all(|i| origin[i].rem_euclid(slot.cell[i]) == 0)
                && sizes[0] % slot.cell[0] as usize == 0
                && sizes[2] % slot.cell[2] as usize == 0
        })
    }
}

#[derive(Default)]
struct Compiler {
    positions: Vec<Position>,
    data: Vec<u32>,
    layers: Vec<Layer>,
    perms: Vec<u8>,
    /// Noise address → (first layer, layer count, bare).
    noises: HashMap<usize, (i32, i32, bool)>,
    /// Spline node address → data offset.
    splines: HashMap<usize, u32>,
    /// Interpolated sampler address → slot.
    slot_ids: HashMap<(usize, [i32; 3]), usize>,
    /// Lattice stream, its root, cell size, inverse.
    slots: Vec<(Stream, usize, [i32; 3], [f32; 3])>,
}

fn address(sampler: &Arc<dyn DensitySampler>) -> usize {
    Arc::as_ptr(sampler).cast::<()>() as usize
}

impl Compiler {
    /// The value number of `sampler` at position `pos` in `stream`. `lattice`
    /// is the cell size when `stream` is a slot's lattice stream.
    fn value(
        &mut self,
        stream: &mut Stream,
        sampler: &Arc<dyn DensitySampler>,
        pos: usize,
        lattice: Option<[i32; 3]>,
    ) -> Result<usize, Unsupported> {
        let key = (address(sampler), pos);
        if let Some(&value) = stream.memo.get(&key) {
            return Ok(value);
        }
        let Some(exported) = sampler.export() else {
            return unsupported(format!("{sampler:?}").chars().take(80).collect::<String>());
        };
        let value = self.exported(stream, exported, pos, lattice)?;
        stream.memo.insert(key, value);
        Ok(value)
    }

    fn emit(stream: &mut Stream, op: Op) -> usize {
        stream.ops.push(op);
        stream.ops.len() - 1
    }

    fn exported(
        &mut self,
        stream: &mut Stream,
        exported: Exported<'_>,
        pos: usize,
        lattice: Option<[i32; 3]>,
    ) -> Result<usize, Unsupported> {
        let base = Instr {
            pos: pos as i32,
            ..Instr::default()
        };
        let plain = |instr: Instr, reads: Vec<(usize, Operand)>| Op {
            instr,
            reads,
            data: Vec::new(),
        };
        Ok(match exported {
            Exported::Constant(value) => Self::emit(
                stream,
                plain(
                    Instr {
                        op: OP_CONST,
                        f: [value, 0.0, 0.0, 0.0],
                        ..base
                    },
                    Vec::new(),
                ),
            ),
            Exported::Gradient {
                axis,
                tiling,
                from,
                to,
                period,
                value,
                factor,
            } => {
                if tiling != TilingMode::ClampToEdge && period == 0 {
                    return unsupported("a repeating gradient with a zero period");
                }
                Self::emit(
                    stream,
                    plain(
                        Instr {
                            op: OP_GRADIENT,
                            a: axis as i32,
                            b: match tiling {
                                TilingMode::ClampToEdge => 0,
                                TilingMode::Repeat => 1,
                                TilingMode::MirroredRepeat => 2,
                            },
                            c: from,
                            d: to,
                            e: period,
                            f: [value, factor, 0.0, 0.0],
                            ..base
                        },
                        Vec::new(),
                    ),
                )
            }
            Exported::Unary { input, operation } => {
                let (kind, f) = unary(operation)?;
                let input = self.value(stream, input, pos, lattice)?;
                Self::emit(
                    stream,
                    plain(
                        Instr {
                            op: OP_UNARY,
                            b: kind,
                            f,
                            ..base
                        },
                        vec![(input, Operand::A)],
                    ),
                )
            }
            Exported::Binary {
                left,
                right,
                operation,
            } => {
                let kind = match operation {
                    BinaryOp::Add => 0,
                    BinaryOp::Subtract => 1,
                    BinaryOp::Multiply => 2,
                    BinaryOp::Divide => 3,
                    BinaryOp::Minimum { .. } => 4,
                    BinaryOp::Maximum { .. } => 5,
                };
                let left = self.value(stream, left, pos, lattice)?;
                let right = self.value(stream, right, pos, lattice)?;
                Self::emit(
                    stream,
                    plain(
                        Instr {
                            op: OP_BINARY,
                            c: kind,
                            ..base
                        },
                        vec![(left, Operand::A), (right, Operand::B)],
                    ),
                )
            }
            Exported::Cache(input) => self.value(stream, input, pos, lattice)?,
            Exported::Interpolated {
                input,
                cell_size,
                inverse,
            } => {
                if let Some(cell) = lattice {
                    // Sampled on its own lattice, an interpolated sampler is its
                    // input (the CPU's aligned path), when the lattices agree.
                    let fixed = self.positions[pos];
                    let aligned = (0..3).all(|i| {
                        fixed.mask & (1 << i) == 0
                            || [fixed.x, fixed.y, fixed.z][i].rem_euclid(cell_size[i]) == 0
                    });
                    if cell != cell_size || !aligned {
                        return unsupported(
                            "an interpolated sampler inside another with other cells",
                        );
                    }
                    return self.value(stream, input, pos, lattice);
                }
                if pos != 0 {
                    return unsupported("an interpolated sampler under a slice");
                }
                let key = Arc::as_ptr(input).cast::<()>() as usize;
                let slot = match self.slot_ids.get(&(key, cell_size)) {
                    Some(&slot) => slot,
                    None => {
                        let mut lattice_stream = Stream::default();
                        let root = self.value(&mut lattice_stream, input, 0, Some(cell_size))?;
                        self.slots.push((lattice_stream, root, cell_size, inverse));
                        let slot = self.slots.len() - 1;
                        self.slot_ids.insert((key, cell_size), slot);
                        slot
                    }
                };
                Self::emit(
                    stream,
                    plain(
                        Instr {
                            op: OP_INTERP,
                            a: slot as i32,
                            ..base
                        },
                        Vec::new(),
                    ),
                )
            }
            Exported::Lerp {
                alpha,
                first,
                second,
            } => {
                let alpha = self.value(stream, alpha, pos, lattice)?;
                let mut instr = Instr {
                    op: OP_LERP,
                    b: -1,
                    c: -1,
                    ..base
                };
                let mut reads = vec![(alpha, Operand::A)];
                for (end, operand, constant) in [(first, Operand::B, 0), (second, Operand::C, 1)] {
                    match end {
                        ExportedValue::Constant(value) => instr.f[constant] = value,
                        ExportedValue::Sampler(sampler) => {
                            reads.push((self.value(stream, sampler, pos, lattice)?, operand))
                        }
                    }
                }
                Self::emit(stream, plain(instr, reads))
            }
            Exported::RangeChoice {
                input,
                min_inclusive,
                max_exclusive,
                inside,
                outside,
            } => {
                let input = self.value(stream, input, pos, lattice)?;
                let inside = self.value(stream, inside, pos, lattice)?;
                let outside = self.value(stream, outside, pos, lattice)?;
                Self::emit(
                    stream,
                    plain(
                        Instr {
                            op: OP_RANGE,
                            f: [min_inclusive, max_exclusive, 0.0, 0.0],
                            ..base
                        },
                        vec![
                            (input, Operand::A),
                            (inside, Operand::B),
                            (outside, Operand::C),
                        ],
                    ),
                )
            }
            Exported::IntervalSelect {
                input,
                thresholds,
                branches,
            } => {
                let input = self.value(stream, input, pos, lattice)?;
                let mut data: Vec<u32> = thresholds.iter().map(|t| t.to_bits()).collect();
                let mut reads = vec![(input, Operand::A)];
                for branch in branches {
                    let value = self.value(stream, branch, pos, lattice)?;
                    reads.push((value, Operand::Data(data.len())));
                    data.push(0);
                }
                Self::emit(
                    stream,
                    Op {
                        instr: Instr {
                            op: OP_ISELECT,
                            b: branches.len() as i32,
                            ..base
                        },
                        reads,
                        data,
                    },
                )
            }
            Exported::Noise {
                noise,
                xz_scale,
                y_scale,
            } => {
                let (first, count, bare) = self.noise(noise)?;
                Self::emit(
                    stream,
                    plain(
                        Instr {
                            op: OP_NOISE,
                            a: first,
                            b: count,
                            c: i32::from(bare),
                            g: [xz_scale, y_scale],
                            ..base
                        },
                        Vec::new(),
                    ),
                )
            }
            Exported::ShiftB { noise } => {
                let (first, count, bare) = self.noise(noise)?;
                Self::emit(
                    stream,
                    plain(
                        Instr {
                            op: OP_SHIFTB,
                            a: first,
                            b: count,
                            c: i32::from(bare),
                            ..base
                        },
                        Vec::new(),
                    ),
                )
            }
            Exported::Shifted {
                noise,
                xz_scale,
                y_scale,
                shift_x,
                shift_y,
                shift_z,
            } => {
                let (first, count, bare) = self.noise(noise)?;
                let x = self.value(stream, shift_x, pos, lattice)?;
                let mut reads = vec![(x, Operand::C)];
                let mut instr = Instr {
                    op: OP_SHIFTED,
                    a: first,
                    b: count,
                    e: -1,
                    f: [if bare { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0],
                    g: [xz_scale, y_scale],
                    ..base
                };
                if let Some(shift_y) = shift_y {
                    reads.push((self.value(stream, shift_y, pos, lattice)?, Operand::E));
                } else {
                    instr.e = -1;
                }
                let z = self.value(stream, shift_z, pos, lattice)?;
                reads.push((z, Operand::D));
                Self::emit(stream, plain(instr, reads))
            }
            Exported::Slice { input, axes } => {
                let mut position = self.positions[pos];
                let mut fix = |axis: usize, value: i32| {
                    position.mask |= 1 << axis;
                    match axis {
                        0 => position.x = value,
                        1 => position.y = value,
                        _ => position.z = value,
                    }
                };
                match axes {
                    SliceAxes::X(x) => fix(0, x),
                    SliceAxes::Y(y) => fix(1, y),
                    SliceAxes::Z(z) => fix(2, z),
                    SliceAxes::Xz { x, z } => {
                        fix(0, x);
                        fix(2, z);
                    }
                }
                let pos = match self.positions.iter().position(|p| *p == position) {
                    Some(index) => index,
                    None => {
                        self.positions.push(position);
                        self.positions.len() - 1
                    }
                };
                self.value(stream, input, pos, lattice)?
            }
            Exported::Spline {
                spline,
                coordinates,
            } => {
                let node = match spline {
                    CubicSpline::Constant(value) => {
                        return Ok(Self::emit(
                            stream,
                            plain(
                                Instr {
                                    op: OP_CONST,
                                    f: [*value, 0.0, 0.0, 0.0],
                                    ..base
                                },
                                Vec::new(),
                            ),
                        ));
                    }
                    CubicSpline::Multipoint(_) => self.spline(spline),
                };
                if coordinates.len() > MAX_SPLINE_COORDINATES {
                    return unsupported(format!("a spline on {} coordinates", coordinates.len()));
                }
                let mut data = vec![coordinates.len() as u32];
                let mut reads = Vec::new();
                for coordinate in coordinates {
                    let value = self.value(stream, coordinate, pos, lattice)?;
                    reads.push((value, Operand::Data(data.len())));
                    data.push(0);
                }
                Self::emit(
                    stream,
                    Op {
                        instr: Instr {
                            op: OP_SPLINE,
                            a: node as i32,
                            ..base
                        },
                        reads,
                        data,
                    },
                )
            }
            // The fallback: a context binding the field is refused by the caller
            // (`context_binds`), as is one with a blender (`context_blends`).
            Exported::Field { fallback, .. } => self.value(stream, fallback, pos, lattice)?,
            Exported::BlendDensity(input) => self.value(stream, input, pos, lattice)?,
        })
    }

    /// A noise's layers: (first, count, bare).
    fn noise(&mut self, noise: &Arc<dyn Noise>) -> Result<(i32, i32, bool), Unsupported> {
        let key = Arc::as_ptr(noise).cast::<()>() as usize;
        if let Some(&known) = self.noises.get(&key) {
            return Ok(known);
        }
        let first = self.layers.len() as i32;
        let bare = match export_noise(&**noise) {
            Some(ExportedNoise::Perlin(perlin)) => {
                self.layer(perlin, None, 1.0, 1.0);
                true
            }
            Some(ExportedNoise::Smeared(smeared)) => {
                self.layer_table(smeared.table(), Some(smeared.fudge_y_scale()), 1.0, 1.0);
                true
            }
            Some(ExportedNoise::Stack(stack)) => {
                for layer in stack.layers() {
                    match export_noise(&*layer.noise) {
                        Some(ExportedNoise::Perlin(perlin)) => {
                            self.layer(perlin, None, layer.frequency, layer.amplitude)
                        }
                        Some(ExportedNoise::Smeared(smeared)) => self.layer_table(
                            smeared.table(),
                            Some(smeared.fudge_y_scale()),
                            layer.frequency,
                            layer.amplitude,
                        ),
                        _ => return unsupported("a noise stack with a layer that is not Perlin"),
                    }
                }
                false
            }
            None => return unsupported("a noise that is not Perlin or a stack of Perlin"),
        };
        let count = self.layers.len() as i32 - first;
        self.noises.insert(key, (first, count, bare));
        Ok((first, count, bare))
    }

    fn layer(&mut self, perlin: &PerlinNoise, smear: Option<f64>, frequency: f64, amplitude: f32) {
        self.layer_table(perlin.table(), smear, frequency, amplitude);
    }

    fn layer_table(
        &mut self,
        table: &horizon_core::noise::GradientTable,
        smear: Option<f64>,
        frequency: f64,
        amplitude: f32,
    ) {
        let perm = self.perms.len() as i32;
        self.perms.extend_from_slice(table.permutations());
        self.layers.push(Layer {
            offsets: *table.offsets(),
            frequency,
            smear: smear.unwrap_or(0.0),
            amplitude,
            smeared: i32::from(smear.is_some()),
            perm,
            pad: 0,
        });
    }

    /// A multipoint spline's data offset, its children written after it.
    fn spline(&mut self, spline: &CubicSpline) -> u32 {
        let CubicSpline::Multipoint(node) = spline else {
            unreachable!("constant splines are not nodes");
        };
        let key = Arc::as_ptr(node).cast::<()>() as usize;
        if let Some(&offset) = self.splines.get(&key) {
            return offset;
        }
        let offset = self.data.len() as u32;
        let points = node.points();
        self.data.push(node.coordinate() as u32);
        self.data.push(points.len() as u32);
        for point in points {
            self.data
                .extend([point.location.to_bits(), point.derivative.to_bits(), 0, 0]);
        }
        for (i, point) in points.iter().enumerate() {
            let at = offset as usize + 2 + i * 4;
            match &point.value {
                CubicSpline::Constant(value) => {
                    self.data[at + 2] = 0;
                    self.data[at + 3] = value.to_bits();
                }
                child => {
                    let child = self.spline(child);
                    self.data[at + 2] = 1;
                    self.data[at + 3] = child;
                }
            }
        }
        self.splines.insert(key, offset);
        offset
    }
}

/// `UnaryOp` as density.hip's kind and parameters.
fn unary(operation: UnaryOp) -> Result<(i32, [f32; 4]), Unsupported> {
    let one = |kind, value| Ok((kind, [value, 0.0, 0.0, 0.0]));
    match operation {
        UnaryOp::Abs => one(0, 0.0),
        UnaryOp::Negate => one(1, 0.0),
        UnaryOp::Square => one(2, 0.0),
        UnaryOp::Cube => one(3, 0.0),
        UnaryOp::Reciprocal => one(4, 0.0),
        UnaryOp::Sign => one(5, 0.0),
        UnaryOp::Squeeze => one(6, 0.0),
        UnaryOp::LeakyRelu(factor) => one(7, factor),
        UnaryOp::Add(value) => one(8, value),
        UnaryOp::SubtractFrom(value) => one(9, value),
        UnaryOp::Multiply(value) => one(10, value),
        UnaryOp::DivideInto(value) => one(11, value),
        UnaryOp::Minimum(value) => one(12, value),
        UnaryOp::Maximum(value) => one(13, value),
        UnaryOp::ConstantRangeChoice {
            min_inclusive,
            max_exclusive,
            inside,
            outside,
        } => Ok((14, [min_inclusive, max_exclusive, inside, outside])),
        UnaryOp::Clamp { min, max } => Ok((15, [min, max, 0.0, 0.0])),
        other => unsupported(format!("unary {other:?}")),
    }
}

/// Allocates registers (a value's register is free after its last read) and
/// writes the instructions, their data appended to `data`.
fn render(stream: Stream, root: usize, data: &mut Vec<u32>) -> Result<Code, Unsupported> {
    let count = stream.ops.len();
    let mut last_use = vec![0_usize; count];
    for (index, op) in stream.ops.iter().enumerate() {
        for &(value, _) in &op.reads {
            last_use[value] = index;
        }
    }
    last_use[root] = usize::MAX;
    let mut register = vec![usize::MAX; count];
    let mut free: Vec<usize> = Vec::new();
    let mut used = 0;
    let mut instrs = Vec::with_capacity(count);
    for (index, op) in stream.ops.into_iter().enumerate() {
        let mut instr = op.instr;
        let mut words = op.data;
        for &(value, operand) in &op.reads {
            let reg = register[value] as i32;
            match operand {
                Operand::A => instr.a = reg,
                Operand::B => instr.b = reg,
                Operand::C => instr.c = reg,
                Operand::D => instr.d = reg,
                Operand::E => instr.e = reg,
                Operand::Data(at) => words[at] = reg as u32,
            }
        }
        // Operands are read before the result is written: their registers can take it.
        for &(value, _) in &op.reads {
            if last_use[value] == index && register[value] != usize::MAX {
                free.push(register[value]);
                register[value] = usize::MAX;
            }
        }
        let out = match free.pop() {
            Some(reg) => reg,
            None => {
                used += 1;
                used - 1
            }
        };
        register[index] = out;
        instr.out = out as i32;
        // A value nobody reads frees its register at once.
        if last_use[index] == 0 && index != root && !free.contains(&out) {
            free.push(out);
        }
        if !words.is_empty() {
            let offset = data.len() as i32;
            data.extend_from_slice(&words);
            match instr.op {
                OP_ISELECT => {
                    // Thresholds then branch registers: `c` is the thresholds'.
                    instr.c = offset;
                }
                OP_SPLINE => instr.b = offset,
                _ => {}
            }
        }
        instrs.push(instr);
    }
    if used > MAX_REGS {
        return unsupported(format!("{used} registers"));
    }
    Ok(Code {
        instrs,
        root: register[root] as i32,
    })
}

/// [`DensityProgram`]s on an AMD GPU.
pub struct HipDensity {
    hip: Arc<Hip>,
    module: Module,
}

/// A program's tables in device memory, uploaded once.
pub struct DeviceProgram {
    main: (Buffer, i32, i32),
    slots: Vec<(Buffer, i32, i32, [i32; 3], [f32; 3])>,
    positions: Buffer,
    position_count: i32,
    data: Buffer,
    layers: Buffer,
    perms: Buffer,
    program: DensityProgram,
}

impl DeviceProgram {
    pub fn program(&self) -> &DensityProgram {
        &self.program
    }
}

const BLOCK: u32 = 256;

/// At least one element: a device buffer of nothing is still a valid pointer.
fn padded<T: Copy + Default>(values: &[T]) -> Vec<T> {
    if values.is_empty() {
        vec![T::default()]
    } else {
        values.to_vec()
    }
}

impl HipDensity {
    pub fn new(hip: Arc<Hip>) -> Result<Self, GpuError> {
        let module = hip.load_module(HIP_DENSITY)?;
        // Fail now, not at the first volume, when the device's architecture is missing.
        module.function("density_eval")?;
        module.function("density_interpolate")?;
        Ok(Self { hip, module })
    }

    pub fn hip(&self) -> &Arc<Hip> {
        &self.hip
    }

    pub fn upload(&self, program: &DensityProgram) -> Result<DeviceProgram, GpuError> {
        let code = |code: &Code| -> Result<(Buffer, i32, i32), GpuError> {
            Ok((
                self.hip.upload(&padded(&code.instrs))?,
                code.instrs.len() as i32,
                code.root,
            ))
        };
        let mut slots = Vec::new();
        for slot in &program.slots {
            let (buffer, len, root) = code(&slot.code)?;
            slots.push((buffer, len, root, slot.cell, slot.inverse));
        }
        Ok(DeviceProgram {
            main: code(&program.main)?,
            slots,
            positions: self.hip.upload(&padded(&program.positions))?,
            position_count: program.positions.len() as i32,
            data: self.hip.upload(&padded(&program.data))?,
            layers: self.hip.upload(&padded(&program.layers))?,
            perms: self.hip.upload(&padded(&program.perms))?,
            program: program.clone(),
        })
    }

    /// The graph's `sample_volume` values over volumes of `sizes` (steps 1)
    /// at each origin, volume after volume, each in the CPU's order
    /// (`(x + z * sx) * sy + y`).
    pub fn sample_volumes(
        &self,
        program: &DeviceProgram,
        origins: &[[i32; 3]],
        sizes: [usize; 3],
    ) -> Result<Vec<f32>, GpuError> {
        if let Some(origin) = origins
            .iter()
            .find(|o| !program.program.accepts(**o, sizes))
        {
            return Err(GpuError::new(format!(
                "volume at {origin:?} of {sizes:?} is not whole cells"
            )));
        }
        let [sx, sy, sz] = sizes;
        let per_volume = sx * sy * sz;
        let total = per_volume * origins.len();
        if total == 0 {
            return Ok(Vec::new());
        }
        let flat: Vec<i32> = origins.iter().flatten().copied().collect();
        let origins_buffer = self.hip.upload(&flat)?;
        let interp = self.hip.alloc(4 * total * program.slots.len().max(1))?;
        let eval = self.module.function("density_eval")?;
        let interpolate = self.module.function("density_interpolate")?;
        for (index, (code, len, root, cell, inverse)) in program.slots.iter().enumerate() {
            let cells_y = sy.div_ceil(cell[1] as usize);
            let lattice_sizes = [
                sx / cell[0] as usize + 1,
                cells_y + 1,
                sz / cell[2] as usize + 1,
            ];
            let lattice_total = lattice_sizes.iter().product::<usize>() * origins.len();
            let lattice = self.hip.alloc(4 * lattice_total)?;
            self.eval(
                &eval,
                program,
                (code, *len, *root),
                &origins_buffer,
                lattice_sizes,
                *cell,
                lattice_total,
                None,
                lattice.device_ptr(),
            )?;
            let mut lattice_ptr = lattice.device_ptr();
            let mut volumes = origins.len() as i32;
            let [mut a, mut b, mut c] = sizes.map(|s| s as i32);
            let [mut cx, mut cy, mut cz] = *cell;
            let [mut ix, mut iy, mut iz] = *inverse;
            // SAFETY: inside `interp`, which holds a block volume per slot.
            let mut out =
                unsafe { interp.device_ptr().cast::<f32>().add(index * total) }.cast::<c_void>();
            let mut args: [*mut c_void; 12] = [
                (&raw mut lattice_ptr).cast(),
                (&raw mut volumes).cast(),
                (&raw mut a).cast(),
                (&raw mut b).cast(),
                (&raw mut c).cast(),
                (&raw mut cx).cast(),
                (&raw mut cy).cast(),
                (&raw mut cz).cast(),
                (&raw mut ix).cast(),
                (&raw mut iy).cast(),
                (&raw mut iz).cast(),
                (&raw mut out).cast(),
            ];
            let threads = sx * sz * cells_y * origins.len();
            // SAFETY: the arguments match density_interpolate's parameters and
            // every buffer outlives the launch, which waits for the kernel.
            unsafe { interpolate.launch(threads, BLOCK, &mut args)? };
        }
        let out = self.hip.alloc(4 * total)?;
        let (code, len, root) = &program.main;
        self.eval(
            &eval,
            program,
            (code, *len, *root),
            &origins_buffer,
            sizes,
            [1, 1, 1],
            total,
            Some(&interp),
            out.device_ptr(),
        )?;
        let mut values = vec![0.0_f32; total];
        out.read(&mut values)?;
        Ok(values)
    }

    #[allow(clippy::too_many_arguments)]
    fn eval(
        &self,
        function: &crate::hip::Function<'_>,
        program: &DeviceProgram,
        (code, len, root): (&Buffer, i32, i32),
        origins: &Buffer,
        sizes: [usize; 3],
        steps: [i32; 3],
        total: usize,
        interp: Option<&Buffer>,
        out: *mut c_void,
    ) -> Result<(), GpuError> {
        let mut code_ptr = code.device_ptr();
        let mut code_len = len;
        let mut positions = program.positions.device_ptr();
        let mut position_count = program.position_count;
        let mut data = program.data.device_ptr();
        let mut layers = program.layers.device_ptr();
        let mut perms = program.perms.device_ptr();
        let mut origins_ptr = origins.device_ptr();
        let [mut sx, mut sy, mut sz] = sizes.map(|s| s as i32);
        let [mut step_x, mut step_y, mut step_z] = steps;
        let mut total_arg = total as i64;
        let mut interp_ptr = interp.map_or(std::ptr::null_mut(), Buffer::device_ptr);
        let mut root_arg = root;
        let mut out_ptr = out;
        let mut args: [*mut c_void; 18] = [
            (&raw mut code_ptr).cast(),
            (&raw mut code_len).cast(),
            (&raw mut positions).cast(),
            (&raw mut position_count).cast(),
            (&raw mut data).cast(),
            (&raw mut layers).cast(),
            (&raw mut perms).cast(),
            (&raw mut origins_ptr).cast(),
            (&raw mut sx).cast(),
            (&raw mut sy).cast(),
            (&raw mut sz).cast(),
            (&raw mut step_x).cast(),
            (&raw mut step_y).cast(),
            (&raw mut step_z).cast(),
            (&raw mut total_arg).cast(),
            (&raw mut interp_ptr).cast(),
            (&raw mut root_arg).cast(),
            (&raw mut out_ptr).cast(),
        ];
        // SAFETY: the arguments match density_eval's parameters and every
        // buffer outlives the launch, which waits for the kernel.
        unsafe { function.launch(total, BLOCK, &mut args) }
    }
}
