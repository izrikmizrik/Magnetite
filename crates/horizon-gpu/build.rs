//! Builds the HIP code objects when a HIP SDK is installed (`HIP_PATH`).
//!
//! Without one, empty files are embedded and the HIP backend reports itself
//! as not built, so the game runs on the CPU. CUDA's PTX is built in CI only
//! (docs/design/server-content-delivery.md §8.3).
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

/// AMD architectures the code objects are built for: RDNA2, RDNA3, RDNA4.
const HIP_ARCHES: &[&str] = &[
    "gfx1030", "gfx1031", "gfx1032", "gfx1100", "gfx1101", "gfx1102", "gfx1200", "gfx1201",
];

/// The kernels, each built into `<name>.hipfb`.
const KERNELS: &[&str] = &["noise", "density", "aquifer", "build", "light"];
/// Headers the kernels include.
const HEADERS: &[&str] = &["common.h"];

fn main() {
    for file in KERNELS.iter().map(|name| format!("{name}.hip")) {
        println!("cargo:rerun-if-changed=kernels/{file}");
    }
    for header in HEADERS {
        println!("cargo:rerun-if-changed=kernels/{header}");
    }
    println!("cargo:rerun-if-env-changed=HIP_PATH");
    println!("cargo:rerun-if-env-changed=HORIZON_GPU_NO_HIP");
    println!("cargo:rerun-if-env-changed=HORIZON_GPU_HIP_FLAGS");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let hipcc = env::var_os("HORIZON_GPU_NO_HIP")
        .is_none()
        .then(hipcc)
        .flatten();
    if hipcc.is_some() {
        // hipcc copes badly with paths outside ASCII: compile copies in OUT_DIR.
        for header in HEADERS {
            fs::copy(Path::new("kernels").join(header), out.join(header))
                .expect("copy kernel header");
        }
    }
    for name in KERNELS {
        let object = out.join(format!("{name}.hipfb"));
        let built = hipcc
            .as_ref()
            .is_some_and(|hipcc| build_hip(hipcc, &out, name, &object));
        if !built {
            fs::write(&object, []).expect("write empty HIP code object");
        }
    }
}

fn hipcc() -> Option<PathBuf> {
    let hip = env::var_os("HIP_PATH")?;
    let hipcc =
        PathBuf::from(&hip)
            .join("bin")
            .join(if cfg!(windows) { "hipcc.exe" } else { "hipcc" });
    if hipcc.exists() {
        Some(hipcc)
    } else {
        println!("cargo:warning=HIP_PATH has no hipcc; the HIP backend is not built");
        None
    }
}

fn build_hip(hipcc: &Path, out: &Path, name: &str, object: &Path) -> bool {
    let source = out.join(format!("{name}.hip"));
    fs::copy(format!("kernels/{name}.hip"), &source).expect("copy kernel source");
    let mut command = Command::new(hipcc);
    command
        .arg("--genco")
        // No runtime or host headers: the kernels need none, and clang's HIP
        // wrappers clash with newer MSVC's C++ library.
        .arg("-nogpuinc")
        .arg("-O3")
        // Bit-exact with the CPU: no fused multiply-add, no fast math, keep denormals.
        .arg("-ffp-contract=off")
        .arg("-fno-fast-math")
        .arg("-fno-gpu-flush-denormals-to-zero");
    for arch in HIP_ARCHES {
        command.arg(format!("--offload-arch={arch}"));
    }
    // For checking the bit-exact tests themselves: `-ffp-contract=fast` here
    // must make them fail.
    if let Ok(extra) = env::var("HORIZON_GPU_HIP_FLAGS") {
        command.args(extra.split_whitespace());
    }
    command.arg("-o").arg(object).arg(&source);
    match command.status() {
        Ok(status) if status.success() => true,
        Ok(status) => {
            println!("cargo:warning=hipcc failed on {name}.hip ({status}); it is not built");
            false
        }
        Err(error) => {
            println!("cargo:warning=cannot run hipcc ({error}); the HIP backend is not built");
            false
        }
    }
}
