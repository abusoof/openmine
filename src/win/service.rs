//! Reading the state of a Windows service. We only watch services; we never change them.

use super::wide;
use std::ffi::c_void;

const SC_MANAGER_CONNECT: u32 = 0x1;
const SERVICE_QUERY_STATUS: u32 = 0x4;
const ERROR_SERVICE_DOES_NOT_EXIST: i32 = 1060;
const SERVICE_STOPPED: u32 = 1;
const SERVICE_RUNNING: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceState {
    Running,
    Stopped,
    Missing,
    /// Starting, stopping, paused, or a state we could not read (the Windows number).
    Other(u32),
}

/// A service-manager handle, closed on drop.
struct ScHandle(*mut c_void);

impl Drop for ScHandle {
    fn drop(&mut self) {
        // SAFETY: the handle came from OpenSCManagerW or OpenServiceW and is closed once.
        unsafe { CloseServiceHandle(self.0) };
    }
}

pub fn service_state(name: &str) -> ServiceState {
    // SAFETY: null names mean this computer's active database; the result is checked.
    let manager = unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT) };
    if manager.is_null() {
        return ServiceState::Other(0);
    }
    let manager = ScHandle(manager);
    let name = wide(name);
    // SAFETY: the manager handle is open and the name is zero-terminated UTF-16.
    let service = unsafe { OpenServiceW(manager.0, name.as_ptr(), SERVICE_QUERY_STATUS) };
    if service.is_null() {
        return match std::io::Error::last_os_error().raw_os_error() {
            Some(ERROR_SERVICE_DOES_NOT_EXIST) => ServiceState::Missing,
            _ => ServiceState::Other(0),
        };
    }
    let service = ScHandle(service);
    let mut status = [0u32; 7];
    // SAFETY: SERVICE_STATUS is seven DWORDs; the service handle is open.
    if unsafe { QueryServiceStatus(service.0, status.as_mut_ptr()) } == 0 {
        return ServiceState::Other(0);
    }
    match status[1] {
        SERVICE_RUNNING => ServiceState::Running,
        SERVICE_STOPPED => ServiceState::Stopped,
        other => ServiceState::Other(other),
    }
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenSCManagerW(machine: *const u16, database: *const u16, access: u32) -> *mut c_void;
    fn OpenServiceW(manager: *mut c_void, name: *const u16, access: u32) -> *mut c_void;
    fn QueryServiceStatus(service: *mut c_void, status: *mut u32) -> i32;
    fn CloseServiceHandle(handle: *mut c_void) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_service_is_missing() {
        assert_eq!(service_state("oc24-no-such-service"), ServiceState::Missing);
        assert_eq!(service_state("EventLog"), ServiceState::Running, "the event log always runs");
    }
}
