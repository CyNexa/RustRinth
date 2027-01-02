//! Windows process identity. The PID alone is unsafe after a launcher restart.
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows_sys::Win32::{
    Foundation::{ERROR_INVALID_PARAMETER, FILETIME, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        WaitForSingleObject,
    },
};

/// Creation time in Unix microseconds. Older second-resolution records cannot
/// safely authorize a stop request and deliberately never compare equal.
pub fn identity(pid: u32) -> io::Result<Option<i64>> {
    // SAFETY: no borrowed pointers; ownership of a successful handle passes to OwnedHandle.
    let raw = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        )
    };
    if raw.is_null() {
        let err = io::Error::last_os_error();
        return if err.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            Ok(None)
        } else {
            Err(err)
        };
    }
    // SAFETY: OpenProcess returned a non-null owned process handle.
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut created = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: the handle remains live, and all output buffers are distinct and valid.
    unsafe {
        match WaitForSingleObject(handle.as_raw_handle(), 0) {
            WAIT_OBJECT_0 => return Ok(None),
            WAIT_TIMEOUT => {}
            _ => return Err(io::Error::last_os_error()),
        }
        if GetProcessTimes(
            handle.as_raw_handle(),
            &mut created,
            &mut exit,
            &mut kernel,
            &mut user,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    let ticks = (i64::from(created.dwHighDateTime) << 32) | i64::from(created.dwLowDateTime);
    Ok(Some((ticks - 116_444_736_000_000_000) / 10))
}

#[cfg(test)]
mod tests {
    #[test]
    fn identity_is_stable_and_disappears_after_exit() {
        let mut child = std::process::Command::new("cmd.exe")
            .args(["/D", "/Q"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let time = super::identity(pid).unwrap().unwrap();
        assert!(time > 1_000_000_000_000_000);
        assert_eq!(super::identity(pid).unwrap(), Some(time));
        child.wait().unwrap();
        assert_eq!(super::identity(pid).unwrap(), None);
    }
}
