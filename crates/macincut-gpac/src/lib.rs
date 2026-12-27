//! Optional configuration generation via a replaceable local GPAC runtime.
//! There is no build-time or link-time dependency on GPAC.
#![deny(unsafe_op_in_unsafe_fn)]
use libloading::Library;
use macincut_core::{Codec, ConfigProvider, Error, Result};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

static GPAC: Mutex<()> = Mutex::new(());
type Generate = unsafe extern "C" fn(u32, *const u8, u32, *mut u8, u32, *mut u32) -> i32;
fn failure(e: impl std::fmt::Display) -> Error {
    Error::Config(e.to_string())
}

/// Lazy provider. Use one process-wide copy of this adapter for all callers.
pub struct Gpac {
    directory: Option<PathBuf>,
}
impl Gpac {
    /// Load only the runtime packaged beside the current executable.
    pub fn bundled() -> Self {
        Self { directory: None }
    }
    /// For hosts that install their libraries elsewhere.
    ///
    /// # Safety
    /// The directory must contain trusted native code with the supplied C ABI.
    pub unsafe fn from_directory(directory: PathBuf) -> Self {
        Self {
            directory: Some(directory),
        }
    }
    fn path(&self) -> Result<PathBuf> {
        let mut dir = if let Some(d) = &self.directory {
            d.canonicalize()?
        } else {
            let exe = std::env::current_exe()?;
            exe.parent()
                .ok_or_else(|| failure("no executable directory"))?
                .join("macincut-runtime")
        };
        dir.push(format!("macincut_config{}", std::env::consts::DLL_SUFFIX));
        Ok(dir)
    }
}

fn load(path: &Path) -> Result<Library> {
    // SAFETY: absolute trusted installation path, never derived from audio or cwd.
    let lib = unsafe {
        #[cfg(windows)]
        {
            use libloading::os::windows::{
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
                Library as WinLibrary,
            };
            WinLibrary::load_with_flags(
                path,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
            .map(Library::from)
        }
        #[cfg(not(windows))]
        {
            Library::new(path)
        }
    };
    lib.map_err(|e| {
        failure(format!(
            "unable to load {} ({e}). Install the matching macincut-runtime beside macincut",
            path.display()
        ))
    })
}

impl ConfigProvider for Gpac {
    fn config(&self, codec: Codec, first: &[u8]) -> Result<Vec<u8>> {
        let _lock = GPAC
            .lock()
            .map_err(|_| failure("GPAC runtime lock poisoned"))?;
        let lib = load(&self.path()?)?;
        let size = u32::try_from(first.len()).map_err(failure)?;
        let kind = match codec {
            Codec::Ac4 => 0,
            Codec::Eac3 => 1,
        };
        let mut data = vec![0; 1024 * 1024];
        let mut len = 0u32;
        // SAFETY: signatures match config_bridge.c. The library is live until
        // both calls return. Neither call retains pointers or owns Rust memory.
        let status = unsafe {
            let abi = lib
                .get::<unsafe extern "C" fn() -> u32>(b"macincut_config_abi\0")
                .map_err(failure)?;
            if abi() != 1 {
                return Err(failure("incompatible GPAC or bridge ABI"));
            }
            let generate = lib
                .get::<Generate>(b"macincut_config_v1\0")
                .map_err(failure)?;
            generate(
                kind,
                first.as_ptr(),
                size,
                data.as_mut_ptr(),
                data.len() as u32,
                &mut len,
            )
        };
        if status != 0 || len == 0 || len as usize > data.len() {
            return Err(failure(format!(
                "GPAC rejected {codec:?} configuration ({status})"
            )));
        }
        data.truncate(len as usize);
        Ok(data)
    }
}
