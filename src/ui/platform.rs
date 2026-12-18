//! Native platform dialogs.
//!
//! On Windows this is a small safe wrapper around the classic common file dialogs
//! (`GetOpenFileNameW` / `GetSaveFileNameW`) and the shell folder browser
//! (`SHBrowseForFolderW`). On other platforms every function returns `None` and the
//! UI falls back to its path-entry modal.
//!
//! All three functions block until the user finishes with the dialog, so they must
//! be called on the UI thread and never from a unit test. Only the pure UTF-16 buffer
//! helpers are unit-tested.
//!
//! # Notes on the folder browser
//!
//! `windows-sys` only exports `SHBrowseForFolderW`, `SHGetPathFromIDListW` and
//! `BROWSEINFOW` when the `Win32_UI_Shell_Common` feature is enabled, which this
//! crate does not turn on. The two entry points and the `BROWSEINFOW` layout are
//! therefore declared locally (see [`windows::BrowseInfoW`]); they come from the same
//! `shell32.dll` that `windows-sys` already links. The shell-allocated PIDL is freed
//! with `CoTaskMemFree` from `Win32::System::Com`.

use std::path::{Path, PathBuf};

/// Shows a native "select folder" dialog and returns the chosen directory.
///
/// `start` is initially selected when it is an existing directory. Returns `None`
/// when the user cancels, the dialog cannot be shown, or the selection is not a
/// filesystem path (for example a virtual shell folder).
#[cfg(windows)]
pub fn pick_folder(start: Option<&Path>) -> Option<PathBuf> {
    windows::pick_folder(start)
}

/// Stub for non-Windows targets: the UI falls back to its path-entry modal.
#[cfg(not(windows))]
pub fn pick_folder(_start: Option<&Path>) -> Option<PathBuf> {
    None
}

/// Shows a native "open file" dialog and returns the chosen file.
///
/// `start` is used as the initial directory when it is an existing directory.
/// Returns `None` when the user cancels or the dialog cannot be shown.
#[cfg(windows)]
pub fn pick_file(start: Option<&Path>) -> Option<PathBuf> {
    windows::pick_file(start)
}

/// Stub for non-Windows targets: the UI falls back to its path-entry modal.
#[cfg(not(windows))]
pub fn pick_file(_start: Option<&Path>) -> Option<PathBuf> {
    None
}

/// Shows a native "save file" dialog and returns the chosen path.
///
/// `suggested_name` pre-fills the file name field when it is not empty, and `start`
/// is used as the initial directory when it is an existing directory. The user is
/// prompted before overwriting an existing file. Returns `None` when the user
/// cancels or the dialog cannot be shown.
#[cfg(windows)]
pub fn pick_save_path(suggested_name: &str, start: Option<&Path>) -> Option<PathBuf> {
    windows::pick_save_path(suggested_name, start)
}

/// Stub for non-Windows targets: the UI falls back to its path-entry modal.
#[cfg(not(windows))]
pub fn pick_save_path(_suggested_name: &str, _start: Option<&Path>) -> Option<PathBuf> {
    None
}

#[cfg(windows)]
mod windows {
    use std::ffi::{OsStr, OsString, c_void};
    use std::mem;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};
    use std::ptr;

    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree,
        CoUninitialize,
    };
    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, GetSaveFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR,
        OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };
    use windows_sys::Win32::UI::Shell::{
        BFFM_INITIALIZED, BFFM_SETSELECTIONW, BIF_EDITBOX, BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId, SendMessageW,
    };

    /// Capacity of the file dialog buffer in UTF-16 units. `MAX_PATH` is 260; 32,768
    /// units keeps long paths working while staying within what `nMaxFile` accepts.
    const FILE_BUFFER_LEN: usize = 32_768;
    /// Capacity of the folder browser path/display buffers in UTF-16 units.
    const PATH_BUFFER_LEN: usize = 32_768;

    const OPEN_TITLE: &str = "Open File";
    const SAVE_TITLE: &str = "Save File";
    const FOLDER_TITLE: &str = "Select Folder";

    /// Filter list for the file dialogs: display name, pattern, then the terminating
    /// empty string (`"All Files (*.*)\0*.*\0\0"`).
    const ALL_FILES_FILTER: &str = "All Files (*.*)\0*.*\0\0";

    /// `BROWSEINFOW` from `shlobj_core.h` (see the module docs for why it is local).
    #[repr(C)]
    struct BrowseInfoW {
        hwnd_owner: HWND,
        pidl_root: *const c_void,
        display_name: *mut u16,
        title: *const u16,
        flags: u32,
        callback: Option<unsafe extern "system" fn(HWND, u32, LPARAM, LPARAM) -> i32>,
        lparam: LPARAM,
        image: i32,
    }

    // `SHBrowseForFolderW` / `SHGetPathFromIDListW` are plain shell32 exports; the
    // prototypes match `shlobj_core.h` and the layout of `BrowseInfoW` above.
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHBrowseForFolderW(info: *const BrowseInfoW) -> *mut c_void;
        fn SHGetPathFromIDListW(pidl: *const c_void, path: *mut u16) -> i32;
    }

    /// Convert any `OsStr` (including non-Unicode names) into a NUL-terminated UTF-16 buffer.
    fn wide_null(text: &OsStr) -> Vec<u16> {
        text.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn path_to_wide(path: &Path) -> Vec<u16> {
        wide_null(path.as_os_str())
    }

    /// Copy `text` into `buffer` as a NUL-terminated UTF-16 string, truncating to fit.
    ///
    /// Returns `true` when the whole text plus the terminator fit in `buffer`. The
    /// buffer always ends with a NUL unit (when it is non-empty), and unused slots
    /// are zeroed so the dialogs see an empty suggestion.
    fn fill_buffer(buffer: &mut [u16], text: &OsStr) -> bool {
        let Some(max_units) = buffer.len().checked_sub(1) else {
            return false;
        };
        let wide: Vec<u16> = text.encode_wide().collect();
        let fits = wide.len() <= max_units;
        let copy_len = wide.len().min(max_units);
        buffer[..copy_len].copy_from_slice(&wide[..copy_len]);
        buffer[copy_len..].fill(0);
        fits
    }

    /// Decode a NUL-terminated UTF-16 buffer (as filled in by the dialogs) into a path.
    ///
    /// Returns `None` when the buffer is empty or starts with a NUL (the dialog left
    /// it blank). A buffer without a terminator is read to the end.
    fn buffer_to_path(buffer: &[u16]) -> Option<PathBuf> {
        let len = buffer
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(buffer.len());
        if len == 0 {
            return None;
        }
        let text = OsString::from_wide(&buffer[..len]);
        // `from_wide` cannot produce an empty string from a non-empty slice.
        Some(PathBuf::from(text))
    }

    /// Normalize a caller-supplied start location to an existing directory.
    fn start_directory(start: Option<&Path>) -> Option<&Path> {
        start.filter(|path| path.is_dir())
    }

    /// Owner for a modal dialog: the current foreground window, but only when it
    /// belongs to this process (i.e. SnowEditor's own window). A null owner would
    /// leave the main window enabled and let the dialog fall behind it; owning the
    /// dialog to another application's window would be worse.
    fn active_owner() -> HWND {
        // SAFETY: both calls take plain handles/out-pointers and have no preconditions.
        // The out-pointer is a valid stack `u32` and is only read after a non-null
        // handle is returned.
        unsafe {
            let foreground = GetForegroundWindow();
            if foreground.is_null() {
                return ptr::null_mut();
            }
            let mut process_id = 0u32;
            GetWindowThreadProcessId(foreground, &mut process_id);
            if process_id == std::process::id() {
                foreground
            } else {
                ptr::null_mut()
            }
        }
    }

    /// Shared implementation of the open and save common dialogs.
    fn show_file_dialog(
        start: Option<&Path>,
        prefill: Option<&OsStr>,
        flags: u32,
        title: &str,
        save: bool,
    ) -> Option<PathBuf> {
        // Heap buffers: 32K UTF-16 units would be unkind to the stack.
        let mut file_buffer = vec![0u16; FILE_BUFFER_LEN];
        if let Some(prefill) = prefill {
            fill_buffer(&mut file_buffer, prefill);
        }
        // Every buffer passed to the dialog outlives the blocking call below.
        let filter: Vec<u16> = ALL_FILES_FILTER.encode_utf16().collect();
        let title = wide_null(OsStr::new(title));
        let initial_dir = start_directory(start).map(path_to_wide);

        // SAFETY: `OPENFILENAMEW` is a plain C struct whose fields are all integers and
        // pointers; the all-zero bit pattern is valid and leaves optional pointers null.
        let mut dialog: OPENFILENAMEW = unsafe { mem::zeroed() };
        dialog.lStructSize = mem::size_of::<OPENFILENAMEW>() as u32;
        dialog.hwndOwner = active_owner();
        dialog.lpstrFilter = filter.as_ptr();
        dialog.nFilterIndex = 1;
        dialog.lpstrFile = file_buffer.as_mut_ptr();
        dialog.nMaxFile = file_buffer.len() as u32;
        dialog.lpstrInitialDir = initial_dir.as_ref().map_or(ptr::null(), |dir| dir.as_ptr());
        dialog.lpstrTitle = title.as_ptr();
        dialog.Flags = flags;

        // SAFETY: the dialog only writes into the buffers referenced above (bounded by
        // `nMaxFile`, `nFilterIndex` and the NUL-terminated UTF-16 strings); they are
        // kept alive until this function returns and the dialog does not retain the
        // pointers. `dialog` is a valid, fully initialised OPENFILENAMEW on the stack.
        let accepted = unsafe {
            if save {
                GetSaveFileNameW(&mut dialog)
            } else {
                GetOpenFileNameW(&mut dialog)
            }
        };
        if accepted == 0 {
            return None; // cancelled, or the dialog failed to open
        }
        buffer_to_path(&file_buffer)
    }

    pub(super) fn pick_file(start: Option<&Path>) -> Option<PathBuf> {
        let flags = OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | OFN_FILEMUSTEXIST;
        show_file_dialog(start, None, flags, OPEN_TITLE, false)
    }

    pub(super) fn pick_save_path(suggested_name: &str, start: Option<&Path>) -> Option<PathBuf> {
        let flags = OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | OFN_OVERWRITEPROMPT;
        let prefill = (!suggested_name.is_empty()).then(|| OsStr::new(suggested_name));
        show_file_dialog(start, prefill, flags, SAVE_TITLE, true)
    }

    /// Keeps the calling thread in a single-threaded apartment while the folder dialog
    /// is open. Only successful `CoInitializeEx` calls are balanced with `CoUninitialize`.
    struct ComGuard {
        ready: bool,
    }

    impl ComGuard {
        fn init() -> Self {
            let mode = (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32;
            // SAFETY: a null reserved pointer is the documented value and `mode` is a
            // valid COINIT bitmask; no pointers cross this call.
            let hr = unsafe { CoInitializeEx(ptr::null(), mode) };
            // S_OK (0) and S_FALSE (1) are success and both require CoUninitialize.
            // Failures (e.g. RPC_E_CHANGED_MODE) must not be balanced.
            let ready = hr >= 0;
            Self { ready }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.ready {
                // SAFETY: this balances the successful CoInitializeEx in `init`; the
                // reference count keeps COM alive for any earlier initializer.
                unsafe { CoUninitialize() };
            }
        }
    }

    /// `BFFM_INITIALIZED` handler that selects the starting folder.
    ///
    /// `data` carries a pointer to the NUL-terminated UTF-16 path owned by
    /// `pick_folder`; that buffer stays alive (and unmoved) for the entire modal
    /// `SHBrowseForFolderW` call, during which the shell invokes this callback.
    unsafe extern "system" fn browse_initial_selection(
        hwnd: HWND,
        message: u32,
        _lparam: LPARAM,
        data: LPARAM,
    ) -> i32 {
        if message == BFFM_INITIALIZED && data != 0 {
            // SAFETY: `hwnd` is the browse dialog's window, `data` is the valid
            // NUL-terminated UTF-16 path described above, and BFFM_SETSELECTIONW with
            // wParam = TRUE interprets lParam as exactly that kind of pointer.
            unsafe {
                SendMessageW(hwnd, BFFM_SETSELECTIONW, 1, data);
            }
        }
        0
    }

    pub(super) fn pick_folder(start: Option<&Path>) -> Option<PathBuf> {
        // BIF_NEWDIALOGSTYLE needs COM initialised as an STA on the calling thread.
        // When COM is already initialised in another mode, fall back to the classic
        // dialog, which works without it.
        let com = ComGuard::init();
        let mut flags = BIF_RETURNONLYFSDIRS;
        if com.ready {
            flags |= BIF_NEWDIALOGSTYLE | BIF_EDITBOX;
        }

        let title = wide_null(OsStr::new(FOLDER_TITLE));
        let start_dir = start_directory(start).map(path_to_wide);
        // The shell fills in the display name; the selected path is read from the PIDL.
        let mut display_name = vec![0u16; PATH_BUFFER_LEN];
        let callback: Option<unsafe extern "system" fn(HWND, u32, LPARAM, LPARAM) -> i32> =
            start_dir.as_ref().map(|_| {
                browse_initial_selection
                    as unsafe extern "system" fn(HWND, u32, LPARAM, LPARAM) -> i32
            });
        let info = BrowseInfoW {
            hwnd_owner: active_owner(),
            pidl_root: ptr::null(),
            display_name: display_name.as_mut_ptr(),
            title: title.as_ptr(),
            flags,
            callback,
            // Only read by the callback, which is set exactly when `start_dir` is Some.
            lparam: start_dir.as_ref().map_or(0, |path| path.as_ptr() as LPARAM),
            image: 0,
        };

        // SAFETY: `info` is a fully initialised BROWSEINFOW and every buffer/string it
        // points to (title, display_name, start_dir) outlives this blocking modal call.
        // The shell returns either null or a PIDL allocated with the COM task allocator.
        let pidl = unsafe { SHBrowseForFolderW(&info) };
        if pidl.is_null() {
            return None; // cancelled, or the dialog could not be created
        }
        let mut path_buffer = vec![0u16; PATH_BUFFER_LEN];
        // SAFETY: `pidl` is a valid shell PIDL and `path_buffer` holds far more than the
        // MAX_PATH UTF-16 units the shell writes.
        let ok = unsafe { SHGetPathFromIDListW(pidl, path_buffer.as_mut_ptr()) };
        // SAFETY: the shell allocated the PIDL for this call; it must be released with
        // CoTaskMemFree exactly once, whether or not the path lookup succeeded.
        unsafe { CoTaskMemFree(pidl as *const c_void) };
        if ok == 0 {
            return None; // not a filesystem path (e.g. a virtual folder)
        }
        buffer_to_path(&path_buffer)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn all_files_filter_is_double_nul_terminated() {
            let wide: Vec<u16> = ALL_FILES_FILTER.encode_utf16().collect();
            assert!(wide.ends_with(&[0, 0]));
            // One display name / pattern pair, so exactly two interior/terminal zeros,
            // with the pattern separated from the display name by a single NUL.
            let text: String = ALL_FILES_FILTER.to_string();
            assert_eq!(text, "All Files (*.*)\0*.*\0\0");
            assert_eq!(wide.iter().filter(|&&unit| unit == 0).count(), 3);
        }

        #[test]
        fn fill_buffer_writes_text_and_zero_terminator() {
            let mut buffer = vec![0xFFFFu16; 8];
            assert!(fill_buffer(&mut buffer, OsStr::new("abc")));
            assert_eq!(&buffer[..4], &[b'a' as u16, b'b' as u16, b'c' as u16, 0]);
            assert_eq!(&buffer[4..], &[0, 0, 0, 0]);
        }

        #[test]
        fn fill_buffer_truncates_and_keeps_terminator() {
            let mut buffer = vec![0xFFFFu16; 4];
            assert!(!fill_buffer(&mut buffer, OsStr::new("abcdef")));
            assert_eq!(buffer, vec![b'a' as u16, b'b' as u16, b'c' as u16, 0]);

            // Exactly three units plus the terminator fit.
            let mut exact = vec![0xFFFFu16; 4];
            assert!(fill_buffer(&mut exact, OsStr::new("abc")));
            assert_eq!(exact, vec![b'a' as u16, b'b' as u16, b'c' as u16, 0]);

            // One unit of slack: a single char fits, two do not.
            let mut one = vec![0xFFFFu16; 2];
            assert!(fill_buffer(&mut one, OsStr::new("x")));
            assert_eq!(one, vec![b'x' as u16, 0]);
            assert!(!fill_buffer(&mut one, OsStr::new("xy")));
            assert_eq!(one, vec![b'x' as u16, 0]);
        }

        #[test]
        fn fill_buffer_handles_empty_text_and_tiny_buffers() {
            let mut buffer = vec![0xFFFFu16; 4];
            assert!(fill_buffer(&mut buffer, OsStr::new("")));
            assert_eq!(buffer, vec![0, 0, 0, 0]);

            // Only room for the terminator: nothing fits besides the empty string.
            let mut single = [0xFFFFu16; 1];
            assert!(!fill_buffer(&mut single, OsStr::new("a")));
            assert_eq!(single, [0]);

            let mut none: [u16; 0] = [];
            assert!(!fill_buffer(&mut none, OsStr::new("a")));
        }

        #[test]
        fn fill_buffer_preserves_non_bmp_and_surrogate_names() {
            // A non-BMP character becomes a surrogate pair; an unpaired surrogate (valid
            // in NTFS names) is copied through unchanged.
            let mut buffer = vec![0u16; 8];
            let name = OsString::from_wide(&[0x00E9, 0xD83D, 0xDE00, 0xD800]);
            assert!(fill_buffer(&mut buffer, &name));
            assert_eq!(&buffer[..6], &[0x00E9, 0xD83D, 0xDE00, 0xD800, 0, 0]);
        }

        #[test]
        fn buffer_to_path_reads_up_to_the_first_nul() {
            let mut buffer = vec![0u16; 64];
            assert!(fill_buffer(&mut buffer, OsStr::new("C:\\proj\\main.rs")));
            assert_eq!(
                buffer_to_path(&buffer),
                Some(PathBuf::from("C:\\proj\\main.rs"))
            );
        }

        #[test]
        fn buffer_to_path_rejects_blank_buffers() {
            assert_eq!(buffer_to_path(&[0u16; 8]), None);
            assert_eq!(buffer_to_path(&[]), None);
            assert_eq!(buffer_to_path(&[0, b'x' as u16]), None);
        }

        #[test]
        fn buffer_to_path_reads_unterminated_buffer_to_the_end() {
            let units: Vec<u16> = "abc".encode_utf16().collect();
            assert_eq!(buffer_to_path(&units), Some(PathBuf::from("abc")));
        }

        #[test]
        fn buffer_to_path_round_trips_odd_names() {
            let units: Vec<u16> = vec![0x0061, 0xD800, 0x0062, 0];
            let path = buffer_to_path(&units).unwrap();
            let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
            assert_eq!(wide, vec![0x0061, 0xD800, 0x0062]);
        }

        #[test]
        fn buffer_round_trip_through_fill_and_decode() {
            let original = PathBuf::from("C:\\Users\\callu\\Music\\SnowEditor\\src\\main.rs");
            let mut buffer = vec![0u16; FILE_BUFFER_LEN];
            assert!(fill_buffer(&mut buffer, original.as_os_str()));
            assert_eq!(buffer_to_path(&buffer), Some(original));
        }
    }
}
