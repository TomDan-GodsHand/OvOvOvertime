//! 原生「另存为」对话框（导出 CSV 时现场选择路径）。
//!
//! 仅 Windows 有实现；其它平台返回 None，由调用方回退到默认目录。
//! 直接调用 comdlg32 的 `GetSaveFileNameW`，不引入额外 crate。

use std::path::{Path, PathBuf};

/// 当前平台是否支持原生「另存为」对话框。
pub fn is_supported() -> bool {
    cfg!(windows)
}

/// 弹出一个「另存为」对话框，返回用户选择的文件路径；取消返回 None。
///
/// - `title`：对话框标题；
/// - `initial_dir`：初始目录；
/// - `default_name`：默认文件名（如 `加班明细_2026-09-26_2026-10-25.csv`）；
/// - `filter_label`：文件类型说明，如 `CSV 文件 (*.csv)`；
/// - `def_ext`：默认扩展名（不带点）。
pub fn pick_save_path(
    title: &str,
    initial_dir: Option<&Path>,
    default_name: &str,
    filter_label: &str,
    def_ext: &str,
) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        windows_impl::pick(title, initial_dir, default_name, filter_label, def_ext)
    }
    #[cfg(not(windows))]
    {
        let _ = (title, initial_dir, default_name, filter_label, def_ext);
        None
    }
}
#[cfg(windows)]
mod windows_impl {
    use std::ffi::c_void;
    use std::path::{Path, PathBuf};

    #[repr(C)]
    struct OpenFileNameW {
        l_struct_size: u32,
        hwnd_owner: *mut c_void,
        h_instance: *mut c_void,
        lpstr_filter: *const u16,
        lpstr_custom_filter: *mut u16,
        n_max_cust_filter: u32,
        n_filter_index: u32,
        lpstr_file: *mut u16,
        n_max_file: u32,
        lpstr_file_title: *mut u16,
        n_max_file_title: u32,
        lpstr_initial_dir: *const u16,
        lpstr_title: *const u16,
        flags: u32,
        n_file_offset: u16,
        n_file_extension: u16,
        lpstr_def_ext: *const u16,
        l_cust_data: isize,
        lpfn_hook: *mut c_void,
        lp_template_name: *const u16,
        pv_reserved: *mut c_void,
        dw_reserved: u32,
        flags_ex: u32,
    }

    #[link(name = "comdlg32")]
    unsafe extern "system" {
        fn GetSaveFileNameW(ofn: *mut OpenFileNameW) -> i32;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetActiveWindow() -> *mut c_void;
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, co_init: u32) -> i32;
        fn CoUninitialize();
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub(super) fn pick(
        title: &str,
        initial_dir: Option<&Path>,
        default_name: &str,
        filter_label: &str,
        def_ext: &str,
    ) -> Option<PathBuf> {
        // 对话框是 COM/shell 组件：确保当前线程已初始化（已初始化会返回 S_FALSE，`不重复 uninit）。
        let hr = unsafe { CoInitializeEx(std::ptr::null_mut(), 0x2) }; // COINIT_APARTMENTTHREADED
        let initialized = hr == 0;

        let mut file_buf: Vec<u16> = vec![0u16; 1024];
        let name = wide(default_name);
        let copy_len = name.len().min(file_buf.len());
        file_buf[..copy_len].copy_from_slice(&name[..copy_len]);

        let filter = wide(&format!("{filter_label}\0*.{def_ext}\0所有文件 (*.*)\0*.*\0"));
        let title_w = wide(title);
        let ext_w = wide(def_ext);
        let dir_w = initial_dir.map(|dir| wide(&dir.to_string_lossy()));

        let mut ofn = OpenFileNameW {
            l_struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
            hwnd_owner: unsafe { GetActiveWindow() },
            h_instance: std::ptr::null_mut(),
            lpstr_filter: filter.as_ptr(),
            lpstr_custom_filter: std::ptr::null_mut(),
            n_max_cust_filter: 0,
            n_filter_index: 1,
            lpstr_file: file_buf.as_mut_ptr(),
            n_max_file: file_buf.len() as u32,
            lpstr_file_title: std::ptr::null_mut(),
            n_max_file_title: 0,
            lpstr_initial_dir: dir_w
                .as_ref()
                .map(|dir| dir.as_ptr())
                .unwrap_or(std::ptr::null()),
            lpstr_title: title_w.as_ptr(),
            // OFN_OVERWRITEPROMPT | OFN_HIDEREADONLY | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | OFN_EXPLORER
            flags: 0x0000_0002 | 0x0000_0004 | 0x0000_0008 | 0x0000_0800 | 0x0008_0000,
            n_file_offset: 0,
            n_file_extension: 0,
            lpstr_def_ext: ext_w.as_ptr(),
            l_cust_data: 0,
            lpfn_hook: std::ptr::null_mut(),
            lp_template_name: std::ptr::null(),
            pv_reserved: std::ptr::null_mut(),
            dw_reserved: 0,
            flags_ex: 0,
        };

        let ok = unsafe { GetSaveFileNameW(&mut ofn) };
        if initialized {
            unsafe { CoUninitialize() };
        }
        if ok == 0 {
            return None;
        }

        let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
        let path = String::from_utf16_lossy(&file_buf[..end]);
        if path.trim().is_empty() {
            None
        } else {
            Some(PathBuf::from(path))
        }
    }
}