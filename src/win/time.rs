//! The local time of this computer.

/// Year, month, day, hour, minute, second.
pub fn local_time() -> (u16, u8, u8, u8, u8, u8) {
    let mut t = [0u16; 8];
    // SAFETY: SYSTEMTIME is eight WORDs, and `t` is eight WORDs that live for the call.
    unsafe { GetLocalTime(t.as_mut_ptr()) };
    (t[0], t[1] as u8, t[3] as u8, t[4] as u8, t[5] as u8, t[6] as u8)
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetLocalTime(time: *mut u16);
}
