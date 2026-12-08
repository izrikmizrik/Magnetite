//! Builds the HIP code objects when a HIP SDK is installed (`HIP_PATH`).
//!
//! Without one, an empty file is embedded and the HIP backend reports itself
//! as not built, so the game runs on the CPU. CUDA's PTX is built in CI only
//! (docs/design/server-content-delivery.md §8.3).
use std::{env, fs, path::PathBuf, process::Command};

/// AMD architectures the code objects are built for: RDNA2, RDNA3, RDNA4.
const HIP_ARCHES: &[&str] = &[
    "gfx1030", "gfx1031", "gfx1032", "gfx1100", "gfx1101", "gfx1102", "gfx1200", "gfx1201",
];

fn main() {
    println!("cargo:rerun-if-changed=kernels/noise.hip");
    println!("cargo:rerun-if-env-changed=HIP_PATH");
    println!("cargo:rerun-if-env-changed=HORIZON_GPU_NO_HIP");
    println!("cargo:rerun-if-env-changed=HORIZON_GPU_HIP_FLAGS");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let object = out.join("noise.hipfb");
    let built = env::var_os("HORIZON_GPU_NO_HIP").is_none() && build_hip(&out, &object);
    if !built {
        fs::write(&object, []).expect("write empty HIP code object");
    }
}

fn build_hip(out: &std::path::Path, object: &std::path::Path) -> bool {
    let Some(hip) = env::var_os("HIP_PATH") else {
        return false;
    };
    let hipcc = PathBuf::from(&hip)
        .join("bin")
        .join(if cfg!(windows) { "hipcc.exe" } else { "hipcc" });
    if !hipcc.exists() {
        println!("cargo:warning=HIP_PATH has no hipcc; the HIP backend is not built");
        return false;
    }
    // hipcc copes badly with paths outside ASCII: compile a copy from OUT_DIR.
    let source = out.join("noise.hip");
    fs::copy("kernels/noise.hip", &source).expect("copy kernel source");
    let mut command = Command::new(&hipcc);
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
            println!("cargo:warning=hipcc failed ({status}); the HIP backend is not built");
            false
        }
        Err(error) => {
            println!("cargo:warning=cannot run hipcc ({error}); the HIP backend is not built");
            false
        }
    }
}
