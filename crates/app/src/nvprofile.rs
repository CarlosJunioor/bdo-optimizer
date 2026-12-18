//! Read-only view of the NVIDIA driver's "Black Desert" profile, via NVAPI.
//!
//! Profile Inspector writes the profile and needs administrator rights; *reading*
//! it does not. That is what lets the home screen show what the driver really
//! holds instead of inferring it from this app's own undo record, which says
//! only that an apply was once started.

use std::ffi::c_void;

use windows::core::{s, w};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};

type Handle = *mut c_void;
const OK: i32 = 0;
const PROFILE_NOT_FOUND: i32 = -163;
const SETTING_NOT_FOUND: i32 = -160;

const INITIALIZE: u32 = 0x0150_E828;
const CREATE_SESSION: u32 = 0x0694_D52E;
const DESTROY_SESSION: u32 = 0xDAD9_CFF8;
const LOAD_SETTINGS: u32 = 0x375D_BD6B;
const FIND_PROFILE: u32 = 0x7E4A_9A0B;
const GET_SETTING: u32 = 0x73BF_8338;

/// `NVDRS_SETTING_V1`. The two value unions are 4100 bytes; a dword setting
/// uses the first four.
#[repr(C)]
struct Setting {
    version: u32,
    name: [u16; 2048],
    id: u32,
    kind: u32,
    location: u32,
    is_current_predefined: u32,
    is_predefined_valid: u32,
    predefined: u32,
    _predefined_rest: [u8; 4096],
    current: u32,
    _current_rest: [u8; 4096],
}
const SETTING_V1: u32 = std::mem::size_of::<Setting>() as u32 | 1 << 16;

/// Does the game's driver profile currently hold every one of `wanted`?
///
/// `Ok(false)` also covers a profile that no longer exists, which is what a
/// clean driver install leaves behind. `Err` means it could not be read.
pub fn profile_holds(wanted: &[(u32, u32)]) -> Result<bool, String> {
    // SAFETY: the library comes from System32 only and is never unloaded, so the
    // looked-up pointers stay valid. Signatures and the struct layout follow
    // NVIDIA's public nvapi.h; every out-pointer refers to a live local.
    unsafe {
        let library = LoadLibraryExW(w!("nvapi64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
            .map_err(|e| format!("NVIDIA driver library not available: {e}"))?;
        let query: unsafe extern "C" fn(u32) -> *const c_void = std::mem::transmute(
            GetProcAddress(library, s!("nvapi_QueryInterface"))
                .ok_or("NVIDIA driver library has no entry point")?,
        );
        let find = |id: u32| {
            let function = query(id);
            (!function.is_null())
                .then_some(function)
                .ok_or_else(|| format!("NVIDIA driver lacks function {id:#x}"))
        };
        let check = |step: &str, status: i32| {
            (status == OK)
                .then_some(())
                .ok_or_else(|| format!("{step} failed ({status})"))
        };
        let initialize: unsafe extern "C" fn() -> i32 = std::mem::transmute(find(INITIALIZE)?);
        let create: unsafe extern "C" fn(*mut Handle) -> i32 =
            std::mem::transmute(find(CREATE_SESSION)?);
        let destroy: unsafe extern "C" fn(Handle) -> i32 =
            std::mem::transmute(find(DESTROY_SESSION)?);
        let load: unsafe extern "C" fn(Handle) -> i32 = std::mem::transmute(find(LOAD_SETTINGS)?);
        let find_profile: unsafe extern "C" fn(Handle, *const u16, *mut Handle) -> i32 =
            std::mem::transmute(find(FIND_PROFILE)?);
        let get: unsafe extern "C" fn(Handle, Handle, u32, *mut Setting) -> i32 =
            std::mem::transmute(find(GET_SETTING)?);

        check("NvAPI_Initialize", initialize())?;
        let mut session: Handle = std::ptr::null_mut();
        check("NvAPI_DRS_CreateSession", create(&mut session))?;
        let result = (|| {
            check("NvAPI_DRS_LoadSettings", load(session))?;
            // NvAPI_UnicodeString is a fixed 2048-unit buffer, not a C string.
            let mut name = [0u16; 2048];
            for (slot, unit) in name
                .iter_mut()
                .zip(crate::video::PROFILE_NAME.encode_utf16())
            {
                *slot = unit;
            }
            let mut profile: Handle = std::ptr::null_mut();
            match find_profile(session, name.as_ptr(), &mut profile) {
                OK => {}
                PROFILE_NOT_FOUND => return Ok(false),
                status => return Err(format!("NvAPI_DRS_FindProfileByName failed ({status})")),
            }
            for (id, value) in wanted {
                let mut setting: Box<Setting> = Box::new(std::mem::zeroed());
                setting.version = SETTING_V1;
                match get(session, profile, *id, &mut *setting) {
                    OK if setting.current == *value => {}
                    OK | SETTING_NOT_FOUND => return Ok(false),
                    status => return Err(format!("NvAPI_DRS_GetSetting failed ({status})")),
                }
            }
            Ok(true)
        })();
        destroy(session);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setting_layout_matches_nvapi() {
        assert_eq!(std::mem::size_of::<Setting>(), 0x3020);
        assert_eq!(SETTING_V1, 0x13020);
    }

    /// Reads the real driver (writes nothing): `cargo test -- --ignored live_profile`.
    #[test]
    #[ignore]
    fn live_profile_read() {
        println!(
            "{:?}",
            profile_holds(&crate::video::guide_settings(8, false))
        );
        assert_eq!(profile_holds(&[]), Ok(true));
    }
}
