//! Intel Open Image Denoise for finished renders, loaded from its shared library at run time.
//!
//! Nothing is linked: [`Oidn::load`] looks the library up by the `RUSTIUM_OIDN_LIB` variable, next to the program and
//! then by its system name, and returns `None` when it is not installed, so the built-in denoiser stays the fallback.
//! The C API is used through the plain buffer functions, which work on every device OIDN picks (CPU or GPU).

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::PathBuf;

use libloading::Library;

use crate::TraceImage;

/// What went wrong while denoising.
#[derive(Debug, thiserror::Error)]
pub enum OidnError {
    /// The image and the passes do not have the same number of pixels.
    #[error("the denoiser inputs have different sizes")]
    SizeMismatch,
    /// The library lacks a function this code needs (an incompatible version).
    #[error("the Open Image Denoise library has no `{0}`")]
    MissingSymbol(&'static str),
    /// The library reported an error.
    #[error("Open Image Denoise: {0}")]
    Library(String),
}

/// A loaded Open Image Denoise library.
#[derive(Debug)]
pub struct Oidn {
    library: Library,
}

type NewDevice = unsafe extern "C" fn(c_int) -> *mut c_void;
type Device = unsafe extern "C" fn(*mut c_void);
type GetError = unsafe extern "C" fn(*mut c_void, *mut *const c_char) -> c_int;
type NewBuffer = unsafe extern "C" fn(*mut c_void, usize) -> *mut c_void;
type WriteBuffer = unsafe extern "C" fn(*mut c_void, usize, usize, *const c_void);
type ReadBuffer = unsafe extern "C" fn(*mut c_void, usize, usize, *mut c_void);
type Release = unsafe extern "C" fn(*mut c_void);
type NewFilter = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void;
type SetImage = unsafe extern "C" fn(*mut c_void, *const c_char, *mut c_void, c_int, usize, usize, usize, usize, usize);
type SetBool = unsafe extern "C" fn(*mut c_void, *const c_char, bool);
type SetInt = unsafe extern "C" fn(*mut c_void, *const c_char, c_int);

/// `OIDN_FORMAT_FLOAT3`.
const FORMAT_FLOAT3: c_int = 3;
/// `OIDN_QUALITY_HIGH`, for final frames.
const QUALITY_HIGH: c_int = 6;
/// Bytes of one RGBA pixel of `f32`.
const PIXEL_BYTES: usize = 16;

/// Opens one candidate. On Windows only a full path loads, and the library's own folder is searched for the DLLs it
/// needs (the shipped copy keeps the device and oneTBB DLLs beside it); elsewhere the libraries find each other through
/// their own run paths.
fn open(candidate: &std::path::Path) -> Option<Library> {
    #[cfg(windows)]
    {
        use libloading::os::windows::{
            LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, Library as Native,
        };
        // A bare name would be looked up in the working directory, where anyone can plant a DLL: only full paths
        // load, and their dependencies come from the library's own folder and the system folders, never the working
        // directory.
        if !candidate.is_absolute() {
            return None;
        }
        // SAFETY: loading a shared library runs its initialisers; OIDN's are the library's own and have no
        // preconditions on the caller.
        unsafe {
            Native::load_with_flags(
                candidate,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
            )
        }
        .ok()
        .map(Library::from)
    }
    #[cfg(not(windows))]
    {
        // SAFETY: as above, loading runs only the library's own initialisers.
        unsafe { Library::new(candidate) }.ok()
    }
}

impl Oidn {
    /// Loads the library, from `RUSTIUM_OIDN_LIB` when set and by its usual name otherwise; `None` when it is not
    /// there.
    #[must_use]
    pub fn load() -> Option<Self> {
        let named = std::env::var_os("RUSTIUM_OIDN_LIB").map(PathBuf::from);
        let names = [
            "libOpenImageDenoise.so.2",
            "libOpenImageDenoise.so",
            "OpenImageDenoise.dll",
            "libOpenImageDenoise.2.dylib",
            "libOpenImageDenoise.dylib",
        ];
        // A copy shipped with the program (next to it, or in an `oidn` folder there, whose `lib` folder holds the
        // libraries of Linux and macOS) comes before a system-wide one.
        let beside = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf))
            .into_iter()
            .flat_map(|dir| {
                names.iter().flat_map(move |name| {
                    [
                        dir.join("oidn/lib").join(name),
                        dir.join("oidn").join(name),
                        dir.join(name),
                    ]
                })
            });
        let candidates = named.into_iter().chain(beside).chain(names.iter().map(PathBuf::from));
        for candidate in candidates {
            if let Some(library) = open(&candidate) {
                return Some(Self { library });
            }
        }
        None
    }

    fn symbol<T: Copy>(&self, name: &'static str) -> Result<T, OidnError> {
        let wanted = CString::new(name).map_err(|_| OidnError::MissingSymbol(name))?;
        // SAFETY: the type `T` of every call site is the C signature of the function in `oidn.h`.
        unsafe { self.library.get::<T>(wanted.as_bytes_with_nul()) }
            .map(|symbol| *symbol)
            .map_err(|_| OidnError::MissingSymbol(name))
    }

    /// Denoises the colour of `image` (HDR, linear), guided by `albedo` and `normal` when given; both are RGBA `f32`
    /// passes of the same size. The alpha channel is kept as it is.
    ///
    /// # Errors
    ///
    /// Returns an error when the sizes disagree, the library is incompatible or it reports a failure.
    #[expect(
        clippy::multiple_unsafe_ops_per_block,
        reason = "one C call sequence on one device: splitting it per call would only repeat the same safety argument"
    )]
    pub fn denoise(
        &self,
        image: &TraceImage,
        albedo: Option<&[f32]>,
        normal: Option<&[f32]>,
    ) -> Result<TraceImage, OidnError> {
        let pixels = image.width as usize * image.height as usize;
        let bytes = pixels * PIXEL_BYTES;
        if image.rgba.len() != pixels * 4
            || [albedo, normal]
                .into_iter()
                .flatten()
                .any(|pass| pass.len() != pixels * 4)
        {
            return Err(OidnError::SizeMismatch);
        }
        let new_device: NewDevice = self.symbol("oidnNewDevice")?;
        let commit_device: Device = self.symbol("oidnCommitDevice")?;
        let release_device: Release = self.symbol("oidnReleaseDevice")?;
        let get_error: GetError = self.symbol("oidnGetDeviceError")?;
        let new_buffer: NewBuffer = self.symbol("oidnNewBuffer")?;
        let write_buffer: WriteBuffer = self.symbol("oidnWriteBuffer")?;
        let read_buffer: ReadBuffer = self.symbol("oidnReadBuffer")?;
        let release_buffer: Release = self.symbol("oidnReleaseBuffer")?;
        let new_filter: NewFilter = self.symbol("oidnNewFilter")?;
        let set_image: SetImage = self.symbol("oidnSetFilterImage")?;
        let set_bool: SetBool = self.symbol("oidnSetFilterBool")?;
        let set_int: SetInt = self.symbol("oidnSetFilterInt")?;
        let commit_filter: Device = self.symbol("oidnCommitFilter")?;
        let execute_filter: Device = self.symbol("oidnExecuteFilter")?;
        let release_filter: Release = self.symbol("oidnReleaseFilter")?;

        let mut denoised = image.clone();
        // SAFETY: every pointer passed below is either returned by the library itself or points into a slice that
        // outlives the call and holds `bytes` bytes; objects are released in reverse order of creation on every path.
        unsafe {
            let device = new_device(0);
            if device.is_null() {
                return Err(OidnError::Library("no device".into()));
            }
            commit_device(device);
            let check = |step: &str| -> Result<(), OidnError> {
                let mut message: *const c_char = std::ptr::null();
                if get_error(device, &raw mut message) == 0 {
                    return Ok(());
                }
                let text = if message.is_null() {
                    step.to_owned()
                } else {
                    CStr::from_ptr(message).to_string_lossy().into_owned()
                };
                Err(OidnError::Library(text))
            };
            let mut buffers: Vec<*mut c_void> = Vec::new();
            let mut filter: *mut c_void = std::ptr::null_mut();
            let result = (|| {
                check("device")?;
                filter = new_filter(device, c"RT".as_ptr());
                check("filter")?;
                let upload = |data: &[f32], buffers: &mut Vec<*mut c_void>| {
                    let buffer = new_buffer(device, bytes);
                    write_buffer(buffer, 0, bytes, data.as_ptr().cast());
                    buffers.push(buffer);
                    buffer
                };
                let color = upload(&image.rgba, &mut buffers);
                let output = new_buffer(device, bytes);
                buffers.push(output);
                let (width, height) = (image.width as usize, image.height as usize);
                let attach = |name: &CStr, buffer: *mut c_void| {
                    set_image(
                        filter,
                        name.as_ptr(),
                        buffer,
                        FORMAT_FLOAT3,
                        width,
                        height,
                        0,
                        PIXEL_BYTES,
                        0,
                    );
                };
                attach(c"color", color);
                if let Some(albedo) = albedo {
                    let buffer = upload(albedo, &mut buffers);
                    attach(c"albedo", buffer);
                }
                if let Some(normal) = normal {
                    let buffer = upload(normal, &mut buffers);
                    attach(c"normal", buffer);
                }
                attach(c"output", output);
                set_bool(filter, c"hdr".as_ptr(), true);
                set_int(filter, c"quality".as_ptr(), QUALITY_HIGH);
                commit_filter(filter);
                check("commit")?;
                execute_filter(filter);
                check("execute")?;
                let mut out = vec![0.0_f32; pixels * 4];
                read_buffer(output, 0, bytes, out.as_mut_ptr().cast());
                for (pixel, source) in denoised
                    .rgba
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(out.as_chunks::<4>().0.iter())
                {
                    pixel[..3].copy_from_slice(&source[..3]);
                }
                Ok(())
            })();
            if !filter.is_null() {
                release_filter(filter);
            }
            for buffer in buffers.into_iter().rev() {
                release_buffer(buffer);
            }
            release_device(device);
            result?;
        }
        Ok(denoised)
    }
}
