// SPDX-License-Identifier: MIT
//! What NGX has in common under every graphics API: the driver's module, the parameter block, the
//! names a DLSS feature is made and evaluated by. Direct3D 12 calls it in dlss_ngx12.rs, Vulkan in
//! ray_reconstruction/ngx_vk.rs.
use crate::vulkan_sr_inputs::Range;
use rsf_game_sys::backend_result::{FEATURE_FAILED, INVALID_ARGUMENT, MISSING_ENTRY_POINT};
use std::ffi::{CStr, CString, c_char, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr::{null, null_mut};

pub(crate) type Handle = *mut c_void;
pub(crate) type Code = u32;

pub(crate) const SUCCESS: Code = 1;
/// The NGX API these calls follow (`NVSDK_NGX_VERSION_API_MACRO`).
pub(crate) const API: i32 = 0x15;
pub(crate) const SUPER_SAMPLING: i32 = 1;
pub(crate) const RAY_RECONSTRUCTION: i32 = 13;

pub(crate) const IS_HDR: i32 = 1;
pub(crate) const MOTION_LOW_RES: i32 = 1 << 1;
pub(crate) const MOTION_JITTERED: i32 = 1 << 2;
pub(crate) const DEPTH_INVERTED: i32 = 1 << 3;
pub(crate) const AUTO_EXPOSURE: i32 = 1 << 6;

/// `NVSDK_NGX_PerfQuality_Value` of `rsf_quality`: DLAA, quality, balanced, performance, ultra
/// performance.
pub(crate) const QUALITY_VALUES: [i32; 5] = [5, 2, 1, 0, 3];

/// The preset hints, one for each mode, behind the feature's prefix.
pub(crate) const MODES: [&str; 6] = [
    "DLAA",
    "Quality",
    "Balanced",
    "Performance",
    "UltraPerformance",
    "UltraQuality",
];

#[repr(C)]
pub(crate) struct PathList {
    paths: *const *const u16,
    count: u32,
}

#[repr(C)]
pub(crate) struct Logging {
    callback: *const c_void,
    level: i32,
    only_callback: bool,
}

/// `NVSDK_NGX_FeatureCommonInfo`.
#[repr(C)]
pub(crate) struct CommonInfo {
    paths: PathList,
    internal: *const c_void,
    logging: Logging,
}

const _: () = assert!(size_of::<CommonInfo>() == 40);

impl CommonInfo {
    /// Models are looked for in these directories first. NGX may keep what `paths` points to.
    pub(crate) fn over(paths: &[*const u16]) -> Self {
        Self {
            paths: PathList {
                paths: paths.as_ptr(),
                count: paths.len() as u32,
            },
            internal: null(),
            logging: Logging {
                callback: null(),
                level: 0,
                only_callback: false,
            },
        }
    }
}

macro_rules! entries {
    ($($field:ident: $symbol:literal ($($arg:ty),*);)*) => {
        #[derive(Clone, Copy)]
        pub(crate) struct Entries {
            $(pub(crate) $field: unsafe extern "C" fn($($arg),*) -> $crate::dlss_ngx::Code),*
        }

        impl Entries {
            /// The driver's own entry points, which the SDK's library wraps.
            pub(crate) unsafe fn resolve(module: $crate::dlss_ngx::Handle) -> Option<Self> {
                use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
                Some(Self {
                    $($field: unsafe {
                        let entry = GetProcAddress(module, $symbol.as_ptr().cast())?;
                        std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn($($arg),*) -> $crate::dlss_ngx::Code>(entry)
                    }),*
                })
            }
        }
    };
}
pub(crate) use entries;

/// Keeps each call a call: the driver finds its caller's module by the return address.
#[inline(always)]
pub(crate) fn returned(code: Code) -> Code {
    unsafe { std::ptr::read_volatile(&code) }
}

// The getters and setters of `NVSDK_NGX_Parameter`, a class without a virtual destructor. MSVC
// lays overloads out in the reverse of their declaration, within each group of eight.
const SLOT_FLOAT: usize = 6;
const SLOT_UINT: usize = 4;
const SLOT_INT: usize = 3;
const SLOT_D3D12: usize = 1;
const SLOT_POINTER: usize = 0;
const GETTERS: usize = 8;

/// A parameter block of NGX's.
pub(crate) struct Parameters {
    pub(crate) raw: Handle,
    destroy: unsafe extern "C" fn(Handle) -> Code,
}

impl Drop for Parameters {
    fn drop(&mut self) {
        unsafe { (self.destroy)(self.raw) };
    }
}

impl Parameters {
    pub(crate) unsafe fn made(
        make: unsafe extern "C" fn(*mut Handle) -> Code,
        destroy: unsafe extern "C" fn(Handle) -> Code,
    ) -> Result<Self, Code> {
        let mut raw = null_mut();
        let code = returned(unsafe { make(&mut raw) });
        if code != SUCCESS || raw.is_null() {
            return Err(code);
        }
        Ok(Self { raw, destroy })
    }

    unsafe fn slot(&self, index: usize) -> Handle {
        unsafe { (*self.raw.cast::<*const Handle>()).add(index).read() }
    }
}

macro_rules! accessors {
    ($($set:ident $($get:ident)?: $value:ty, $slot:expr;)*) => {
        impl Parameters {
            $(
                pub(crate) fn $set(&self, name: &CStr, value: $value) {
                    unsafe {
                        let call = std::mem::transmute::<Handle, unsafe extern "C" fn(Handle, *const c_char, $value)>(self.slot($slot));
                        call(self.raw, name.as_ptr(), value);
                    }
                }
                $(
                    pub(crate) fn $get(&self, name: &CStr) -> Option<$value> {
                        let mut value = unsafe { std::mem::zeroed() };
                        let code = unsafe {
                            let call = std::mem::transmute::<Handle, unsafe extern "C" fn(Handle, *const c_char, *mut $value) -> Code>(
                                self.slot(GETTERS + $slot),
                            );
                            call(self.raw, name.as_ptr(), &mut value)
                        };
                        (returned(code) == SUCCESS).then_some(value)
                    }
                )?
            )*
        }
    };
}

accessors! {
    set_float: f32, SLOT_FLOAT;
    set_uint get_uint: u32, SLOT_UINT;
    set_int get_int: i32, SLOT_INT;
    set_texture: Handle, SLOT_D3D12;
    set_pointer get_pointer: Handle, SLOT_POINTER;
}

/// What a DLSS feature is made of, by the names both graphics APIs share.
pub(crate) struct Description<'a> {
    /// Of the preset hints: `DLSS` or `RayReconstruction`.
    pub(crate) prefix: &'a str,
    pub(crate) preset: u32,
    pub(crate) render: [u32; 2],
    pub(crate) output: [u32; 2],
    /// One of `QUALITY_VALUES`.
    pub(crate) quality: i32,
    pub(crate) flags: i32,
    /// For ray reconstruction: whether the roughness is the fourth channel of the normals.
    pub(crate) packed_roughness: Option<bool>,
}

impl Parameters {
    pub(crate) fn describe(&self, description: &Description<'_>) {
        for mode in MODES {
            let hint = format!("{}.Hint.Render.Preset.{mode}", description.prefix);
            if let Ok(hint) = CString::new(hint) {
                self.set_uint(&hint, description.preset);
            }
        }
        for (name, value) in [
            (c"CreationNodeMask", 1),
            (c"VisibilityNodeMask", 1),
            (c"Width", description.render[0]),
            (c"Height", description.render[1]),
            (c"OutWidth", description.output[0]),
            (c"OutHeight", description.output[1]),
        ] {
            self.set_uint(name, value);
        }
        self.set_int(c"PerfQualityValue", description.quality);
        self.set_int(c"DLSS.Feature.Create.Flags", description.flags);
        self.set_int(c"DLSS.Enable.Output.Subrects", 0);
        if let Some(packed) = description.packed_roughness {
            self.set_int(c"DLSS.Denoise.Mode", 1);
            self.set_uint(c"DLSS.Roughness.Mode", u32::from(packed));
            self.set_uint(c"DLSS.Use.HW.Depth", 1);
        }
    }

    /// The render size NVIDIA plans for a mode and the range it allows, both ends included, by the
    /// callback of that name in the capabilities ("DLSS Programming Guide", 3.2.2).
    pub(crate) fn plan(
        &self,
        callback: &CStr,
        width: u32,
        height: u32,
        quality: u32,
    ) -> Result<Range, i32> {
        let quality = *QUALITY_VALUES
            .get(quality as usize)
            .ok_or(INVALID_ARGUMENT)?;
        let callback = self
            .get_pointer(callback)
            .filter(|callback| !callback.is_null())
            .ok_or(MISSING_ENTRY_POINT)?;
        self.set_uint(c"Width", width);
        self.set_uint(c"Height", height);
        self.set_int(c"PerfQualityValue", quality);
        self.set_int(c"RTXValue", 0);
        let call = unsafe {
            std::mem::transmute::<Handle, unsafe extern "C" fn(Handle) -> Code>(callback)
        };
        if returned(unsafe { call(self.raw) }) != SUCCESS {
            return Err(FEATURE_FAILED);
        }
        match (self.get_uint(c"OutWidth"), self.get_uint(c"OutHeight")) {
            (Some(width), Some(height)) if width != 0 && height != 0 => {
                let size = |names: [&CStr; 2]| names.map(|name| self.get_uint(name).unwrap_or(0));
                Ok(Range::of(
                    [width, height],
                    size([
                        c"DLSS.Get.Dynamic.Min.Render.Width",
                        c"DLSS.Get.Dynamic.Min.Render.Height",
                    ]),
                    size([
                        c"DLSS.Get.Dynamic.Max.Render.Width",
                        c"DLSS.Get.Dynamic.Max.Render.Height",
                    ]),
                ))
            }
            _ => Err(FEATURE_FAILED),
        }
    }
}

pub(crate) fn wide(path: &std::path::Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// The driver's `nvngx.dll`: where its service says, else in the driver store.
pub(crate) fn load_core() -> Option<Handle> {
    use windows_sys::Win32::System::LibraryLoader::{
        GetModuleHandleW, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
    };
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    for name in ["nvngx.dll", "_nvngx.dll"] {
        let module = unsafe { GetModuleHandleW(wide(name.as_ref()).as_ptr()) };
        if !module.is_null() {
            return Some(module);
        }
    }
    let mut system = [0u16; 260];
    let length = unsafe { GetSystemDirectoryW(system.as_mut_ptr(), system.len() as u32) } as usize;
    let system = PathBuf::from(String::from_utf16_lossy(system.get(..length)?));
    let store = system.join("DriverStore\\FileRepository");
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(store)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("nv"))
        .flat_map(|entry| ["nvngx.dll", "_nvngx.dll"].map(|name| entry.path().join(name)))
        .filter_map(|path| Some((path.metadata().ok()?.modified().ok()?, path)))
        .collect();
    found.sort();
    let paths = [
        core_folder().map(|folder| folder.join("_nvngx.dll")),
        core_folder().map(|folder| folder.join("nvngx.dll")),
    ]
    .into_iter()
    .flatten()
    .chain(found.into_iter().rev().map(|(_, path)| path));
    for path in paths {
        let module = unsafe {
            LoadLibraryExW(
                wide(&path).as_ptr(),
                null_mut(),
                LOAD_WITH_ALTERED_SEARCH_PATH,
            )
        };
        if !module.is_null() {
            return Some(module);
        }
    }
    None
}

/// `FullPath` of the driver service's `NGXCore` key.
fn core_folder() -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let key = wide("SYSTEM\\CurrentControlSet\\Services\\nvlddmkm\\NGXCore".as_ref());
    let value = wide("FullPath".as_ref());
    let mut text = [0u16; 1024];
    let mut bytes = size_of_val(&text) as u32;
    let code = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            text.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    let length = text.iter().position(|&unit| unit == 0)?;
    (code == 0 && length != 0).then(|| String::from_utf16_lossy(&text[..length]).into())
}
