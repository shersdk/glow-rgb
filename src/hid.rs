//! Minimal Windows HID plumbing: find a device by VID/PID, open it, and send or
//! read HID feature reports.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, SP_DEVICE_INTERFACE_DATA,
    SP_DEVICE_INTERFACE_DETAIL_DATA_W, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces,
    SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
};
use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    HIDD_ATTRIBUTES, HIDP_CAPS, HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetFeature,
    HidD_GetHidGuid, HidD_GetPreparsedData, HidD_SetFeature, HidP_GetCaps,
};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// One HID interface on the system.
pub struct Desc {
    pub path: String,
    pub vendor_id: u16,
    pub product_id: u16,
}

/// Every HID interface path on the system, paired with its VID/PID.
pub fn enumerate() -> Vec<Desc> {
    let mut out = Vec::new();
    unsafe {
        let mut guid = std::mem::zeroed();
        HidD_GetHidGuid(&mut guid);

        let set = SetupDiGetClassDevsW(
            &guid,
            std::ptr::null(),
            std::ptr::null_mut(),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        );
        if set == -1isize {
            return out;
        }

        let mut index = 0u32;
        loop {
            let mut iface: SP_DEVICE_INTERFACE_DATA = std::mem::zeroed();
            iface.cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
            if SetupDiEnumDeviceInterfaces(set, std::ptr::null(), &guid, index, &mut iface) == 0 {
                break;
            }
            index += 1;

            let mut required = 0u32;
            SetupDiGetDeviceInterfaceDetailW(
                set,
                &iface,
                std::ptr::null_mut(),
                0,
                &mut required,
                std::ptr::null_mut(),
            );
            if required == 0 {
                continue;
            }

            let mut buf = vec![0u8; required as usize];
            let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
            (*detail).cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            if SetupDiGetDeviceInterfaceDetailW(
                set,
                &iface,
                detail,
                required,
                &mut required,
                std::ptr::null_mut(),
            ) == 0
            {
                continue;
            }

            let path_ptr = (*detail).DevicePath.as_ptr();
            let mut len = 0usize;
            while *path_ptr.add(len) != 0 {
                len += 1;
            }
            let path = OsString::from_wide(std::slice::from_raw_parts(path_ptr, len))
                .to_string_lossy()
                .into_owned();

            let handle = open_path(&path);
            if handle == INVALID_HANDLE_VALUE {
                continue;
            }
            let mut attrs: HIDD_ATTRIBUTES = std::mem::zeroed();
            attrs.Size = std::mem::size_of::<HIDD_ATTRIBUTES>() as u32;
            if HidD_GetAttributes(handle, &mut attrs) != 0 {
                out.push(Desc {
                    path,
                    vendor_id: attrs.VendorID,
                    product_id: attrs.ProductID,
                });
            }
            CloseHandle(handle);
        }
        SetupDiDestroyDeviceInfoList(set);
    }
    out
}

fn open_path(path: &str) -> windows_sys::Win32::Foundation::HANDLE {
    unsafe {
        let w = wide(path);
        CreateFileW(
            w.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null_mut(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        )
    }
}

pub struct Device {
    handle: windows_sys::Win32::Foundation::HANDLE,
    max_feature_len: usize,
    lens: RefCell<HashMap<u8, usize>>,
}

impl Device {
    pub fn open(path: &str) -> Option<Device> {
        unsafe {
            let h = open_path(path);
            if h == INVALID_HANDLE_VALUE {
                return None;
            }
            let mut preparsed: isize = 0;
            if HidD_GetPreparsedData(h, &mut preparsed) == 0 {
                CloseHandle(h);
                return None;
            }
            let mut c: HIDP_CAPS = std::mem::zeroed();
            let status = HidP_GetCaps(preparsed, &mut c);
            HidD_FreePreparsedData(preparsed);
            if status < 0 {
                CloseHandle(h);
                return None;
            }
            Some(Device {
                handle: h,
                max_feature_len: c.FeatureReportByteLength as usize,
                lens: RefCell::new(HashMap::new()),
            })
        }
    }

    /// Longest feature report this device declares.
    pub fn max_feature_len(&self) -> usize {
        self.max_feature_len
    }

    /// Exact byte length of a feature report, discovered by probing: Windows
    /// only accepts a buffer at least as large as the report, so the smallest
    /// length that succeeds is the report's real size.
    pub fn report_len(&self, id: u8) -> Option<usize> {
        if let Some(n) = self.lens.borrow().get(&id) {
            return Some(*n);
        }
        let mut lo = 1usize;
        let mut hi = self.max_feature_len;
        if self.get(id, hi).is_err() {
            return None;
        }
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.get(id, mid).is_ok() {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        self.lens.borrow_mut().insert(id, lo);
        Some(lo)
    }

    fn get(&self, id: u8, len: usize) -> Result<(), u32> {
        let mut buf = vec![0u8; len];
        buf[0] = id;
        unsafe {
            if HidD_GetFeature(self.handle, buf.as_mut_ptr() as *mut _, len as u32) != 0 {
                Ok(())
            } else {
                Err(GetLastError())
            }
        }
    }

    /// Read a feature report of exactly `len` bytes.
    pub fn read(&self, id: u8, len: usize) -> Result<Vec<u8>, u32> {
        let mut buf = vec![0u8; len];
        buf[0] = id;
        unsafe {
            if HidD_GetFeature(self.handle, buf.as_mut_ptr() as *mut _, len as u32) != 0 {
                Ok(buf)
            } else {
                Err(GetLastError())
            }
        }
    }

    /// Send a feature report whose first byte is the report ID.
    pub fn write(&self, buf: &[u8]) -> Result<(), u32> {
        unsafe {
            if HidD_SetFeature(self.handle, buf.as_ptr() as *const _, buf.len() as u32) != 0 {
                Ok(())
            } else {
                Err(GetLastError())
            }
        }
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.handle);
        }
    }
}

pub fn error_text(code: u32) -> String {
    match code {
        0 => "success".into(),
        5 => "access denied (try running as administrator)".into(),
        31 => "the device rejected the report".into(),
        87 => "report id or size not supported".into(),
        122 => "buffer too small".into(),
        1167 => "device not connected".into(),
        other => format!("Win32 error {other}"),
    }
}
