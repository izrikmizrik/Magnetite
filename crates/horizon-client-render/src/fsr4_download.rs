//! On-demand downloader for AMD FidelityFX FSR 4 runtime DLLs (PC-only).
//!
//! Because AMD's `amd_fidelityfx_loader_vk.dll` and `amd_fidelityfx_upscaler_vk.dll` from
//! FidelityFX SDK v2.4.0 are proprietary binary-only libraries (incompatible with Magnetite's
//! LGPL-3.0-or-later source tree), they are never bundled in the repository and are downloaded
//! ONLY when the user explicitly clicks the download button in Graphics Settings.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

const SIGNEDBIN_BASE: &str = "https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/v2.4.0/Kits/FidelityFX/signedbin";

/// Required FSR 4 runtime binary specification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fsr4File {
    pub name: &'static str,
    pub min_bytes: u64,
}

const VULKAN_FILES: [Fsr4File; 2] = [
    Fsr4File {
        name: "amd_fidelityfx_loader_vk.dll",
        min_bytes: 16 * 1024,
    },
    Fsr4File {
        name: "amd_fidelityfx_upscaler_vk.dll",
        min_bytes: 1024 * 1024,
    },
];

/// Current live status of the on-demand FSR 4 component download.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum DownloadStatus {
    Idle,
    Downloading {
        file_index: usize,
        file_count: usize,
        received: u64,
        total: u64,
    },
    Installed,
    Unsupported(String),
    Failed(String),
}

#[derive(Default)]
struct DownloadState {
    in_progress: bool,
    file_index: usize,
    file_count: usize,
    received: u64,
    total: u64,
    error: Option<String>,
}

static STATE: Mutex<DownloadState> = Mutex::new(DownloadState {
    in_progress: false,
    file_index: 0,
    file_count: 0,
    received: 0,
    total: 0,
    error: None,
});

/// 0 = Unknown/Vulkan default on Windows, 1 = Vulkan, 2 = Non-Vulkan backend.
static ACTIVE_BACKEND: AtomicU8 = AtomicU8::new(0);
static JUST_INSTALLED: AtomicBool = AtomicBool::new(false);

/// Records the active renderer backend so the settings button knows if FSR 4 is supported on it.
pub fn set_active_backend(backend: wgpu::Backend) {
    let code = match backend {
        wgpu::Backend::Vulkan => 1,
        _ => 2,
    };
    ACTIVE_BACKEND.store(code, Ordering::Relaxed);
}

/// Directory inside the game folder where downloaded FSR 4 DLLs are stored.
pub fn install_dir() -> PathBuf {
    crate::logging::game_home().join("fsr4")
}

/// Required DLL files for the active OS + backend, or `None` with an explanation when unsupported.
pub fn required_files() -> Result<&'static [Fsr4File], &'static str> {
    if !cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        return Err("FSR 4 components are only distributed for Windows x64");
    }
    if ACTIVE_BACKEND.load(Ordering::Relaxed) == 2 {
        return Err("FSR 4 currently requires the Vulkan graphics API");
    }
    Ok(&VULKAN_FILES)
}

fn is_valid_pe_file(path: &Path, min_bytes: u64) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if meta.len() < min_bytes {
        return false;
    }
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 2];
    f.read_exact(&mut magic).is_ok() && magic == *b"MZ"
}

/// Whether all required FSR 4 binaries are present and valid on disk.
pub fn is_installed() -> bool {
    is_installed_in(&install_dir())
}

fn is_installed_in(dir: &Path) -> bool {
    let Ok(files) = required_files() else {
        return false;
    };
    files
        .iter()
        .all(|f| is_valid_pe_file(&dir.join(f.name), f.min_bytes))
}

/// Returns current download / installation status without triggering any network request.
pub fn status() -> DownloadStatus {
    if let Err(reason) = required_files() {
        return DownloadStatus::Unsupported(reason.to_owned());
    }
    let st = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if st.in_progress {
        return DownloadStatus::Downloading {
            file_index: st.file_index,
            file_count: st.file_count,
            received: st.received,
            total: st.total,
        };
    }
    if let Some(err) = &st.error {
        return DownloadStatus::Failed(err.clone());
    }
    drop(st);
    if is_installed() {
        DownloadStatus::Installed
    } else {
        DownloadStatus::Idle
    }
}

/// Takes and clears the one-shot notification emitted once a download completes cleanly.
pub fn take_just_installed() -> bool {
    JUST_INSTALLED.swap(false, Ordering::AcqRel)
}

/// Starts downloading FSR 4 runtime components into [`install_dir()`] on a background thread.
/// Does nothing if already downloading, already installed, or unsupported on this system/backend.
pub fn start_download() {
    let Ok(files) = required_files() else {
        return;
    };
    if is_installed() {
        return;
    }
    {
        let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        if st.in_progress {
            return;
        }
        st.in_progress = true;
        st.file_index = 0;
        st.file_count = files.len();
        st.received = 0;
        st.total = 0;
        st.error = None;
    }

    let dir = install_dir();
    std::thread::Builder::new()
        .name("horizon-fsr4-download".to_owned())
        .spawn(move || {
            let result = download_all(&dir, files);
            let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
            st.in_progress = false;
            match result {
                Ok(()) => {
                    st.error = None;
                    JUST_INSTALLED.store(true, Ordering::Release);
                    log::info!(
                        "Horizon: FSR 4 components downloaded successfully into {}",
                        dir.display()
                    );
                }
                Err(e) => {
                    log::warn!("Horizon: FSR 4 component download failed: {e}");
                    st.error = Some(e);
                }
            }
        })
        .ok();
}

fn download_all(dir: &Path, files: &[Fsr4File]) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(15))
        .build();

    for (idx, file) in files.iter().enumerate() {
        let dest = dir.join(file.name);
        if is_valid_pe_file(&dest, file.min_bytes) {
            continue;
        }
        let url = format!("{SIGNEDBIN_BASE}/{}", file.name);
        let resp = agent
            .get(&url)
            .set("User-Agent", "Magnetite-Horizon")
            .call()
            .map_err(|e| format!("{}: {e}", file.name))?;
        let content_len = resp
            .header("Content-Length")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        {
            let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
            st.file_index = idx;
            st.file_count = files.len();
            st.received = 0;
            st.total = content_len;
        }

        let part = dir.join(format!("{}.part", file.name));
        let mut out =
            File::create(&part).map_err(|e| format!("could not create {}: {e}", part.display()))?;
        let mut reader = resp.into_reader();
        let mut buf = [0u8; 64 * 1024];
        let mut total_written = 0u64;
        loop {
            let n = reader.read(&mut buf).map_err(|e| {
                let _ = fs::remove_file(&part);
                format!("{}: read failed: {e}", file.name)
            })?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).map_err(|e| {
                let _ = fs::remove_file(&part);
                format!("{}: write failed: {e}", file.name)
            })?;
            total_written += n as u64;
            let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
            st.received = total_written;
        }
        out.flush().ok();
        drop(out);

        if !is_valid_pe_file(&part, file.min_bytes) {
            let _ = fs::remove_file(&part);
            return Err(format!(
                "{}: downloaded file is incomplete or invalid ({total_written} bytes)",
                file.name
            ));
        }
        if dest.exists() {
            let _ = fs::remove_file(&dest);
        }
        fs::rename(&part, &dest).map_err(|e| format!("could not install {}: {e}", file.name))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_dir_is_under_game_home() {
        assert!(install_dir().ends_with("fsr4"));
    }

    #[test]
    fn pe_validation_requires_mz_header_and_min_size() {
        let dir = std::env::temp_dir().join(format!("horizon-fsr4-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let bad_magic = dir.join("bad_magic.dll");
        fs::write(&bad_magic, vec![0x00; 2048]).unwrap();
        assert!(!is_valid_pe_file(&bad_magic, 1024));

        let too_small = dir.join("small.dll");
        fs::write(&too_small, b"MZhello").unwrap();
        assert!(!is_valid_pe_file(&too_small, 1024));

        let valid = dir.join("valid.dll");
        let mut bytes = vec![0u8; 2048];
        bytes[0] = b'M';
        bytes[1] = b'Z';
        fs::write(&valid, &bytes).unwrap();
        assert!(is_valid_pe_file(&valid, 1024));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_status_never_auto_downloads() {
        assert!(!matches!(status(), DownloadStatus::Downloading { .. }));
    }
}
