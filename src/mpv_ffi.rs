//! Dynamic `libloading` FFI bridge for `libmpv` (`mpv/client.h`).
//!
//! All `unsafe` code in `libmpv-rs` is strictly isolated in this module. No compile-time C library
//! linking is required; `libmpv` is discovered and loaded dynamically at runtime.

#![deny(unsafe_op_in_unsafe_fn)]

use std::ffi::{CStr, CString, c_char, c_double, c_int, c_ulong, c_void};
use std::ptr::{self, NonNull};
use std::sync::Arc;

use libloading::Library;
use serde_json::{Map, Number, Value};

use crate::error::{MpvError, Result};
use crate::types::LibmpvProbeResult;

/// `mpv_format::MPV_FORMAT_NONE` (`0`).
const MPV_FORMAT_NONE: c_int = 0;
/// `mpv_format::MPV_FORMAT_STRING` (`1`).
const MPV_FORMAT_STRING: c_int = 1;
/// `mpv_format::MPV_FORMAT_FLAG` (`c_int`, 0 or 1).
const MPV_FORMAT_FLAG: c_int = 3;
/// `mpv_format::MPV_FORMAT_INT64` (`i64`).
const MPV_FORMAT_INT64: c_int = 4;
/// `mpv_format::MPV_FORMAT_DOUBLE` (`f64`).
const MPV_FORMAT_DOUBLE: c_int = 5;
/// `mpv_format::MPV_FORMAT_NODE` (`mpv_node`).
const MPV_FORMAT_NODE: c_int = 6;
/// `mpv_format::MPV_FORMAT_NODE_ARRAY` (`mpv_node_list`).
const MPV_FORMAT_NODE_ARRAY: c_int = 7;
/// `mpv_format::MPV_FORMAT_NODE_MAP` (`mpv_node_list` with keys).
const MPV_FORMAT_NODE_MAP: c_int = 8;
/// `mpv_error::MPV_ERROR_PROPERTY_UNAVAILABLE` (`-10` in `mpv/client.h`).
pub(crate) const MPV_ERROR_PROPERTY_UNAVAILABLE: i32 = -10;
/// Maximum nesting depth when converting recursive `mpv_node` trees into JSON values.
const MAX_NODE_DEPTH: usize = 32;

/// Opaque C `mpv_handle` structure.
#[repr(C)]
pub(crate) struct MpvHandle {
    _private: [u8; 0],
}

/// C ABI `mpv_node` payload union from `mpv/client.h`.
#[repr(C)]
#[derive(Clone, Copy)]
union MpvNodeUnion {
    string: *mut c_char,
    flag: c_int,
    int64: i64,
    double_: c_double,
    list: *mut MpvNodeList,
    ba: *mut c_void,
}

/// C ABI `mpv_node` struct from `mpv/client.h`.
#[repr(C)]
#[derive(Clone, Copy)]
struct MpvNode {
    u: MpvNodeUnion,
    format: c_int,
}

/// C ABI `mpv_node_list` struct from `mpv/client.h`.
#[repr(C)]
struct MpvNodeList {
    num: c_int,
    values: *mut MpvNode,
    keys: *mut *mut c_char,
}

type FnClientApiVersion = unsafe extern "C" fn() -> c_ulong;
type FnErrorString = unsafe extern "C" fn(error: c_int) -> *const c_char;
type FnFree = unsafe extern "C" fn(data: *mut c_void);
type FnFreeNodeContents = unsafe extern "C" fn(node: *mut MpvNode);
type FnCreate = unsafe extern "C" fn() -> *mut MpvHandle;
type FnInitialize = unsafe extern "C" fn(ctx: *mut MpvHandle) -> c_int;
type FnTerminateDestroy = unsafe extern "C" fn(ctx: *mut MpvHandle);
type FnSetOptionString =
    unsafe extern "C" fn(ctx: *mut MpvHandle, name: *const c_char, data: *const c_char) -> c_int;
type FnCommand = unsafe extern "C" fn(ctx: *mut MpvHandle, args: *const *const c_char) -> c_int;
type FnGetPropertyString = unsafe extern "C" fn(ctx: *mut MpvHandle, name: *const c_char) -> *mut c_char;
type FnSetPropertyString =
    unsafe extern "C" fn(ctx: *mut MpvHandle, name: *const c_char, data: *const c_char) -> c_int;
type FnGetProperty =
    unsafe extern "C" fn(ctx: *mut MpvHandle, name: *const c_char, format: c_int, data: *mut c_void) -> c_int;
type FnSetProperty =
    unsafe extern "C" fn(ctx: *mut MpvHandle, name: *const c_char, format: c_int, data: *mut c_void) -> c_int;

/// Dynamically loaded `libmpv` library and resolved C function table.
pub(crate) struct LibmpvLibrary {
    // Kept alive for the entire lifetime of all resolved function pointers and active `MpvHandle`s.
    _library: Library,
    library_path: String,
    client_api_version: String,
    mpv_error_string: FnErrorString,
    mpv_free: FnFree,
    mpv_free_node_contents: FnFreeNodeContents,
    mpv_create: FnCreate,
    mpv_initialize: FnInitialize,
    mpv_terminate_destroy: FnTerminateDestroy,
    mpv_set_option_string: FnSetOptionString,
    mpv_command: FnCommand,
    mpv_get_property_string: FnGetPropertyString,
    mpv_set_property_string: FnSetPropertyString,
    mpv_get_property: FnGetProperty,
    mpv_set_property: FnSetProperty,
}

// SAFETY: Resolved function pointers and `libloading::Library` are immutable once loaded and safe
// to share across threads.
unsafe impl Send for LibmpvLibrary {}
// SAFETY: `LibmpvLibrary` holds only read-only metadata and immutable C function pointers.
unsafe impl Sync for LibmpvLibrary {}

impl LibmpvLibrary {
    /// Returns the resolved library path or soname that was loaded.
    pub(crate) fn library_path(&self) -> &str {
        &self.library_path
    }

    /// Returns the formatted `libmpv` client API version (`"major.minor"`).
    pub(crate) fn client_api_version(&self) -> &str {
        &self.client_api_version
    }

    /// Discovers and dynamically loads `libmpv` from an explicit path, `MPV_LIBRARY_PATH`, or OS defaults.
    pub(crate) fn load(custom_path: Option<&str>) -> Result<Arc<Self>> {
        let candidates = candidate_library_paths(custom_path)?;
        let mut last_errors = Vec::new();

        for candidate in &candidates {
            // SAFETY: Loading a dynamic library executes OS loader initialization for the target
            // `libmpv` binary. We only load caller-provided, `MPV_LIBRARY_PATH`, or standard
            // platform `libmpv` library names.
            match unsafe { Library::new(candidate) } {
                Ok(library) => return Self::from_library(library, candidate.clone()),
                Err(err) => last_errors.push(format!("{candidate}: {err}")),
            }
        }

        Err(MpvError::LibraryNotFound(format!(
            "failed to load libmpv (tried {}): {}",
            candidates.join(", "),
            last_errors.join("; ")
        )))
    }

    fn from_library(library: Library, library_path: String) -> Result<Arc<Self>> {
        // SAFETY: Each symbol signature matches the documented stable C ABI in `mpv/client.h`.
        // The function pointers remain valid because `_library` is stored inside the same
        // `LibmpvLibrary` struct and never dropped while any handle references it via `Arc`.
        unsafe {
            let mpv_client_api_version: FnClientApiVersion =
                load_symbol(&library, b"mpv_client_api_version\0")?;
            let mpv_error_string: FnErrorString = load_symbol(&library, b"mpv_error_string\0")?;
            let mpv_free: FnFree = load_symbol(&library, b"mpv_free\0")?;
            let mpv_free_node_contents: FnFreeNodeContents =
                load_symbol(&library, b"mpv_free_node_contents\0")?;
            let mpv_create: FnCreate = load_symbol(&library, b"mpv_create\0")?;
            let mpv_initialize: FnInitialize = load_symbol(&library, b"mpv_initialize\0")?;
            let mpv_terminate_destroy: FnTerminateDestroy =
                load_symbol(&library, b"mpv_terminate_destroy\0")?;
            let mpv_set_option_string: FnSetOptionString = load_symbol(&library, b"mpv_set_option_string\0")?;
            let mpv_command: FnCommand = load_symbol(&library, b"mpv_command\0")?;
            let mpv_get_property_string: FnGetPropertyString =
                load_symbol(&library, b"mpv_get_property_string\0")?;
            let mpv_set_property_string: FnSetPropertyString =
                load_symbol(&library, b"mpv_set_property_string\0")?;
            let mpv_get_property: FnGetProperty = load_symbol(&library, b"mpv_get_property\0")?;
            let mpv_set_property: FnSetProperty = load_symbol(&library, b"mpv_set_property\0")?;

            // SAFETY: `mpv_client_api_version` takes no arguments and returns `(major << 16) | minor`.
            let raw_version = mpv_client_api_version();
            let major = raw_version >> 16;
            let minor = raw_version & 0xFFFF;
            let client_api_version = format!("{major}.{minor}");

            Ok(Arc::new(Self {
                _library: library,
                library_path,
                client_api_version,
                mpv_error_string,
                mpv_free,
                mpv_free_node_contents,
                mpv_create,
                mpv_initialize,
                mpv_terminate_destroy,
                mpv_set_option_string,
                mpv_command,
                mpv_get_property_string,
                mpv_set_property_string,
                mpv_get_property,
                mpv_set_property,
            }))
        }
    }

    fn error_message(&self, code: c_int) -> String {
        // SAFETY: `mpv_error_string` returns a static NUL-terminated C string for any `c_int`.
        let ptr = unsafe { (self.mpv_error_string)(code) };
        if ptr.is_null() {
            return format!("unknown libmpv error {code}");
        }
        // SAFETY: `ptr` is non-null and points to a static NUL-terminated string owned by `libmpv`.
        unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned()
    }

    fn check_status(&self, status: c_int) -> Result<()> {
        if status >= 0 {
            Ok(())
        } else {
            Err(MpvError::MpvApi {
                code: status,
                message: self.error_message(status),
            })
        }
    }
}

/// Resolves a typed symbol from a loaded `libloading::Library`.
///
/// # Safety
/// Caller must ensure `T` matches the exact C ABI signature of `symbol` in `libmpv` and that
/// the returned function pointer is not invoked after `library` is dropped.
unsafe fn load_symbol<T: Copy>(library: &Library, symbol: &[u8]) -> Result<T> {
    // SAFETY: Caller guarantees `T` matches the C ABI for `symbol` and lifetime is tied to `library`.
    let sym = unsafe { library.get::<T>(symbol) }.map_err(|err| {
        let name = String::from_utf8_lossy(symbol).trim_end_matches('\0').to_owned();
        MpvError::LibrarySymbol(format!("missing libmpv symbol `{name}`: {err}"))
    })?;
    Ok(*sym)
}

/// RAII wrapper ensuring `mpv_free` is always called on strings allocated by `libmpv`.
struct MpvAllocatedString<'a> {
    lib: &'a LibmpvLibrary,
    ptr: NonNull<c_char>,
}

impl<'a> MpvAllocatedString<'a> {
    fn to_string_lossy(&self) -> String {
        // SAFETY: `self.ptr` was returned non-null by `mpv_get_property_string` and points to a
        // valid NUL-terminated string owned until `mpv_free` is called in `Drop`.
        unsafe { CStr::from_ptr(self.ptr.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    }
}

impl Drop for MpvAllocatedString<'_> {
    fn drop(&mut self) {
        // SAFETY: `self.ptr` was allocated by `libmpv` (`mpv_get_property_string`) and has not
        // been freed yet.
        unsafe { (self.lib.mpv_free)(self.ptr.as_ptr().cast::<c_void>()) };
    }
}

/// RAII wrapper ensuring `mpv_free_node_contents` is always called on `MPV_FORMAT_NODE` payloads.
struct MpvOwnedNode<'a> {
    lib: &'a LibmpvLibrary,
    node: MpvNode,
}

impl Drop for MpvOwnedNode<'_> {
    fn drop(&mut self) {
        // SAFETY: `self.node` was populated by a successful `mpv_get_property(..., MPV_FORMAT_NODE)`
        // call and has not been freed yet.
        unsafe { (self.lib.mpv_free_node_contents)(&raw mut self.node) };
    }
}

/// Converts a `libmpv` `mpv_node` tree into a `serde_json::Value`.
///
/// # Safety
/// `node` and all nested `MpvNodeList` / C string pointers reachable from it must be valid
/// `libmpv`-formatted values for the duration of this call.
unsafe fn mpv_node_to_json(node: &MpvNode, depth: usize) -> Value {
    if depth >= MAX_NODE_DEPTH {
        return Value::Null;
    }
    match node.format {
        MPV_FORMAT_NONE => Value::Null,
        MPV_FORMAT_STRING => {
            // SAFETY: `format == MPV_FORMAT_STRING` selects the `string` union arm.
            let ptr = unsafe { node.u.string };
            if ptr.is_null() {
                Value::Null
            } else {
                // SAFETY: `ptr` is non-null and points to a valid NUL-terminated string.
                let s = unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned();
                Value::String(s)
            }
        },
        MPV_FORMAT_FLAG => {
            // SAFETY: `format == MPV_FORMAT_FLAG` selects the `flag` union arm.
            let flag = unsafe { node.u.flag };
            Value::Bool(flag != 0)
        },
        MPV_FORMAT_INT64 => {
            // SAFETY: `format == MPV_FORMAT_INT64` selects the `int64` union arm.
            let val = unsafe { node.u.int64 };
            Value::Number(Number::from(val))
        },
        MPV_FORMAT_DOUBLE => {
            // SAFETY: `format == MPV_FORMAT_DOUBLE` selects the `double_` union arm.
            let val = unsafe { node.u.double_ };
            Number::from_f64(val).map_or(Value::Null, Value::Number)
        },
        MPV_FORMAT_NODE_ARRAY => {
            // SAFETY: `format == MPV_FORMAT_NODE_ARRAY` selects the `list` union arm.
            let list_ptr = unsafe { node.u.list };
            if list_ptr.is_null() {
                return Value::Array(Vec::new());
            }
            // SAFETY: `list_ptr` is non-null and points to a valid `MpvNodeList`.
            let list = unsafe { &*list_ptr };
            let Ok(len) = usize::try_from(list.num) else {
                return Value::Array(Vec::new());
            };
            if len == 0 || list.values.is_null() {
                return Value::Array(Vec::new());
            }
            // SAFETY: `list.values` holds `len` contiguous initialized `MpvNode` items.
            let items = unsafe { std::slice::from_raw_parts(list.values, len) };
            let mut out = Vec::with_capacity(len);
            for item in items {
                // SAFETY: Each child `MpvNode` is owned by the same live root node.
                out.push(unsafe { mpv_node_to_json(item, depth + 1) });
            }
            Value::Array(out)
        },
        MPV_FORMAT_NODE_MAP => {
            // SAFETY: `format == MPV_FORMAT_NODE_MAP` selects the `list` union arm.
            let list_ptr = unsafe { node.u.list };
            if list_ptr.is_null() {
                return Value::Object(Map::new());
            }
            // SAFETY: `list_ptr` is non-null and points to a valid `MpvNodeList`.
            let list = unsafe { &*list_ptr };
            let Ok(len) = usize::try_from(list.num) else {
                return Value::Object(Map::new());
            };
            if len == 0 || list.values.is_null() || list.keys.is_null() {
                return Value::Object(Map::new());
            }
            // SAFETY: `list.values` and `list.keys` each hold `len` initialized entries.
            let values = unsafe { std::slice::from_raw_parts(list.values, len) };
            let keys = unsafe { std::slice::from_raw_parts(list.keys, len) };
            let mut map = Map::with_capacity(len);
            for (&key_ptr, value_node) in keys.iter().zip(values.iter()) {
                if key_ptr.is_null() {
                    continue;
                }
                // SAFETY: `key_ptr` is non-null and points to a NUL-terminated map key.
                let key = unsafe { CStr::from_ptr(key_ptr) }.to_string_lossy().into_owned();
                // SAFETY: `value_node` is a valid `MpvNode` owned by the same root node.
                let val = unsafe { mpv_node_to_json(value_node, depth + 1) };
                map.insert(key, val);
            }
            Value::Object(map)
        },
        _ => Value::Null,
    }
}

/// Owned, initialized `mpv_handle` paired with the loaded `LibmpvLibrary`.
pub(crate) struct RawMpvClient {
    handle: NonNull<MpvHandle>,
    lib: Arc<LibmpvLibrary>,
}

// SAFETY: `libmpv` documents that `mpv_handle` API calls are thread-safe, and `MpvPlayer` further
// serializes all access behind a `Mutex`.
unsafe impl Send for RawMpvClient {}

impl RawMpvClient {
    /// Creates an `mpv_handle`, applies pre-init options, and calls `mpv_initialize`.
    pub(crate) fn create(custom_path: Option<&str>, pre_init_options: &[(String, String)]) -> Result<Self> {
        let lib = LibmpvLibrary::load(custom_path)?;

        // SAFETY: `mpv_create` takes no arguments and returns either a valid newly allocated
        // `mpv_handle` or null on allocation failure.
        let raw = unsafe { (lib.mpv_create)() };
        let handle = NonNull::new(raw).ok_or_else(|| MpvError::MpvApi {
            code: -1,
            message: "mpv_create() returned null handle".to_owned(),
        })?;

        let client = Self { handle, lib };

        for (key, value) in pre_init_options {
            client.set_option_string(key, value)?;
        }

        // SAFETY: `client.handle` is a valid non-null handle returned by `mpv_create` and not yet
        // initialized. If `mpv_initialize` fails, `client` is dropped and cleanly calls
        // `mpv_terminate_destroy`.
        let init_status = unsafe { (client.lib.mpv_initialize)(client.handle.as_ptr()) };
        client.lib.check_status(init_status)?;

        Ok(client)
    }

    pub(crate) fn library_path(&self) -> &str {
        self.lib.library_path()
    }

    pub(crate) fn client_api_version(&self) -> &str {
        self.lib.client_api_version()
    }

    pub(crate) fn set_option_string(&self, name: &str, value: &str) -> Result<()> {
        let c_name = to_cstring(name, "option name")?;
        let c_val = to_cstring(value, "option value")?;
        // SAFETY: `self.handle` is a live `mpv_handle` and both pointers are valid NUL-terminated
        // C strings for the duration of the call.
        let status = unsafe {
            (self.lib.mpv_set_option_string)(self.handle.as_ptr(), c_name.as_ptr(), c_val.as_ptr())
        };
        self.lib.check_status(status)
    }

    pub(crate) fn command(&self, args: &[&str]) -> Result<()> {
        if args.is_empty() {
            return Err(MpvError::InvalidArgument(
                "mpv command requires at least one argument".to_owned(),
            ));
        }
        let mut c_args = Vec::with_capacity(args.len());
        for arg in args {
            c_args.push(to_cstring(arg, "command argument")?);
        }
        let mut ptrs: Vec<*const c_char> = c_args.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(ptr::null());

        // SAFETY: `self.handle` is live, `ptrs` is a valid NULL-terminated array of valid
        // NUL-terminated C strings whose backing `CString`s live for the entire call.
        let status = unsafe { (self.lib.mpv_command)(self.handle.as_ptr(), ptrs.as_ptr()) };
        self.lib.check_status(status)
    }

    pub(crate) fn get_property_string(&self, name: &str) -> Result<Option<String>> {
        let c_name = to_cstring(name, "property name")?;
        // SAFETY: `self.handle` is live and `c_name` is a valid NUL-terminated C string.
        // Returns either null (unavailable/error) or a `libmpv`-allocated string freed via `mpv_free`.
        let ptr = unsafe { (self.lib.mpv_get_property_string)(self.handle.as_ptr(), c_name.as_ptr()) };
        let Some(non_null) = NonNull::new(ptr) else {
            return Ok(None);
        };
        let owned = MpvAllocatedString {
            lib: &self.lib,
            ptr: non_null,
        };
        Ok(Some(owned.to_string_lossy()))
    }

    pub(crate) fn get_property_node(&self, name: &str) -> Result<Option<Value>> {
        let c_name = to_cstring(name, "property name")?;
        let mut node = MpvNode {
            u: MpvNodeUnion { int64: 0 },
            format: MPV_FORMAT_NONE,
        };
        // SAFETY: `self.handle` is live, `c_name` is a valid NUL-terminated C string, and
        // `MPV_FORMAT_NODE` writes a populated `mpv_node` into `&mut node`.
        let status = unsafe {
            (self.lib.mpv_get_property)(
                self.handle.as_ptr(),
                c_name.as_ptr(),
                MPV_FORMAT_NODE,
                (&raw mut node).cast::<c_void>(),
            )
        };
        if status == MPV_ERROR_PROPERTY_UNAVAILABLE {
            return Ok(None);
        }
        self.lib.check_status(status)?;
        let owned = MpvOwnedNode { lib: &self.lib, node };
        // SAFETY: `owned.node` was initialized by `mpv_get_property` and remains valid until `owned` drops.
        Ok(Some(unsafe { mpv_node_to_json(&owned.node, 0) }))
    }

    pub(crate) fn set_property_string(&self, name: &str, value: &str) -> Result<()> {
        let c_name = to_cstring(name, "property name")?;
        let c_val = to_cstring(value, "property value")?;
        // SAFETY: `self.handle` is live and both C strings remain valid for the duration of the call.
        let status = unsafe {
            (self.lib.mpv_set_property_string)(self.handle.as_ptr(), c_name.as_ptr(), c_val.as_ptr())
        };
        self.lib.check_status(status)
    }

    pub(crate) fn get_property_flag(&self, name: &str) -> Result<Option<bool>> {
        let c_name = to_cstring(name, "property name")?;
        let mut flag: c_int = 0;
        // SAFETY: `self.handle` is live, `c_name` is valid, and `MPV_FORMAT_FLAG` writes a single
        // `c_int` to `&mut flag`.
        let status = unsafe {
            (self.lib.mpv_get_property)(
                self.handle.as_ptr(),
                c_name.as_ptr(),
                MPV_FORMAT_FLAG,
                (&raw mut flag).cast::<c_void>(),
            )
        };
        if status == MPV_ERROR_PROPERTY_UNAVAILABLE {
            return Ok(None);
        }
        self.lib.check_status(status)?;
        Ok(Some(flag != 0))
    }

    pub(crate) fn set_property_flag(&self, name: &str, value: bool) -> Result<()> {
        let c_name = to_cstring(name, "property name")?;
        let mut flag: c_int = i32::from(value);
        // SAFETY: `self.handle` is live, `c_name` is valid, and `MPV_FORMAT_FLAG` reads a single
        // `c_int` from `&mut flag`.
        let status = unsafe {
            (self.lib.mpv_set_property)(
                self.handle.as_ptr(),
                c_name.as_ptr(),
                MPV_FORMAT_FLAG,
                (&raw mut flag).cast::<c_void>(),
            )
        };
        self.lib.check_status(status)
    }

    pub(crate) fn get_property_double(&self, name: &str) -> Result<Option<f64>> {
        let c_name = to_cstring(name, "property name")?;
        let mut value: c_double = 0.0;
        // SAFETY: `self.handle` is live, `c_name` is valid, and `MPV_FORMAT_DOUBLE` writes a
        // single `c_double` (`f64`) to `&mut value`.
        let status = unsafe {
            (self.lib.mpv_get_property)(
                self.handle.as_ptr(),
                c_name.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&raw mut value).cast::<c_void>(),
            )
        };
        if status == MPV_ERROR_PROPERTY_UNAVAILABLE {
            return Ok(None);
        }
        self.lib.check_status(status)?;
        Ok(Some(value))
    }
}

impl Drop for RawMpvClient {
    fn drop(&mut self) {
        // SAFETY: `self.handle` is owned exclusively by this `RawMpvClient`, has not been
        // destroyed yet, and `self.lib` is dropped only after `Drop::drop` finishes.
        unsafe { (self.lib.mpv_terminate_destroy)(self.handle.as_ptr()) };
    }
}

/// Probes runtime availability of `libmpv` without creating a playback instance.
pub fn probe_libmpv(custom_path: Option<&str>) -> LibmpvProbeResult {
    match LibmpvLibrary::load(custom_path) {
        Ok(lib) => LibmpvProbeResult {
            available: true,
            library_path: Some(lib.library_path().to_owned()),
            client_api_version: Some(lib.client_api_version().to_owned()),
            error: None,
        },
        Err(err) => LibmpvProbeResult {
            available: false,
            library_path: custom_path.map(str::to_owned),
            client_api_version: None,
            error: Some(err.to_string()),
        },
    }
}

fn to_cstring(value: &str, label: &str) -> Result<CString> {
    CString::new(value)
        .map_err(|_| MpvError::InvalidArgument(format!("{label} must not contain interior NUL bytes")))
}

fn candidate_library_paths(custom_path: Option<&str>) -> Result<Vec<String>> {
    if let Some(explicit) = custom_path {
        let trimmed = explicit.trim();
        if trimmed.is_empty() {
            return Err(MpvError::InvalidArgument(
                "library_path must not be empty when specified".to_owned(),
            ));
        }
        return Ok(vec![trimmed.to_owned()]);
    }

    let mut candidates = Vec::new();
    if let Ok(env_path) = std::env::var("MPV_LIBRARY_PATH") {
        let trimmed = env_path.trim();
        if !trimmed.is_empty() {
            candidates.push(trimmed.to_owned());
        }
    }

    #[cfg(target_os = "linux")]
    {
        candidates.extend(
            ["libmpv.so.2", "libmpv.so.1", "libmpv.so"]
                .into_iter()
                .map(str::to_owned),
        );
    }
    #[cfg(target_os = "macos")]
    {
        candidates.extend(
            [
                "libmpv.2.dylib",
                "libmpv.dylib",
                "/opt/homebrew/lib/libmpv.2.dylib",
                "/opt/homebrew/lib/libmpv.dylib",
                "/usr/local/lib/libmpv.2.dylib",
                "/usr/local/lib/libmpv.dylib",
            ]
            .into_iter()
            .map(str::to_owned),
        );
    }
    #[cfg(target_os = "windows")]
    {
        candidates.extend(
            ["libmpv-2.dll", "mpv-2.dll", "libmpv.dll"]
                .into_iter()
                .map(str::to_owned),
        );
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        candidates.extend(
            ["libmpv.so.2", "libmpv.so.1", "libmpv.so"]
                .into_iter()
                .map(str::to_owned),
        );
    }

    Ok(candidates)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn property_unavailable_code_matches_mpv_client_h() {
        assert_eq!(MPV_ERROR_PROPERTY_UNAVAILABLE, -10);
    }

    #[test]
    fn converts_mpv_node_array_of_maps_into_json() {
        let k_id = CString::new("id").unwrap();
        let k_type = CString::new("type").unwrap();
        let k_selected = CString::new("selected").unwrap();
        let k_time = CString::new("time").unwrap();
        let v_audio = CString::new("audio").unwrap();

        let mut map_keys = [
            k_id.as_ptr().cast_mut(),
            k_type.as_ptr().cast_mut(),
            k_selected.as_ptr().cast_mut(),
            k_time.as_ptr().cast_mut(),
        ];
        let mut map_vals = [
            MpvNode {
                u: MpvNodeUnion { int64: 2 },
                format: MPV_FORMAT_INT64,
            },
            MpvNode {
                u: MpvNodeUnion {
                    string: v_audio.as_ptr().cast_mut(),
                },
                format: MPV_FORMAT_STRING,
            },
            MpvNode {
                u: MpvNodeUnion { flag: 1 },
                format: MPV_FORMAT_FLAG,
            },
            MpvNode {
                u: MpvNodeUnion { double_: 12.5 },
                format: MPV_FORMAT_DOUBLE,
            },
        ];
        let mut map_list = MpvNodeList {
            num: 4,
            values: map_vals.as_mut_ptr(),
            keys: map_keys.as_mut_ptr(),
        };
        let mut array_vals = [MpvNode {
            u: MpvNodeUnion {
                list: &raw mut map_list,
            },
            format: MPV_FORMAT_NODE_MAP,
        }];
        let mut array_list = MpvNodeList {
            num: 1,
            values: array_vals.as_mut_ptr(),
            keys: ptr::null_mut(),
        };
        let root = MpvNode {
            u: MpvNodeUnion {
                list: &raw mut array_list,
            },
            format: MPV_FORMAT_NODE_ARRAY,
        };

        // SAFETY: All backing CStrings, arrays, and MpvNodeLists live for the entire call.
        let json = unsafe { mpv_node_to_json(&root, 0) };
        assert_eq!(json[0]["id"], 2);
        assert_eq!(json[0]["type"], "audio");
        assert_eq!(json[0]["selected"], true);
        assert_eq!(json[0]["time"], 12.5);
    }
}
