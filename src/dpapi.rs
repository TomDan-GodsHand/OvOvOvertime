//! 本机凭据保护（设计文档 §5.4）。
//!
//! 契约：
//! - `protect(plain) -> String`：返回可直接落盘的 token（`dpapi:<b64>` 或 `plain:<原文>`）；
//! - `unprotect(token) -> Result<String>`：还原明文，失败给出用户可读原因；
//! - `is_available()`：当前平台是否支持系统级加密。
//!
//! Windows 使用当前用户绑定的 DPAPI（`CryptProtectData` / `CryptUnprotectData`），
//! 密文在该机器、该用户下才能解开；macOS/Linux 回退成明文 token，由界面明确提示。
//! 这里手写 `extern "system"` 声明，避免为两个 Win32 函数引入 `windows-sys` 依赖。

#[cfg(windows)]
use base64::Engine as _;

/// DPAPI 密文 token 前缀。
const DPAPI_PREFIX: &str = "dpapi:";
/// 明文回退 token 前缀（非 Windows，或 DPAPI 调用失败时）。
const PLAIN_PREFIX: &str = "plain:";

/// 加密（Windows 走 DPAPI，其他平台回退明文 token）。
///
/// 返回 `plain:` 表示本机没有可用的系统级加密；调用方应在界面上明确告知用户
/// 「凭据以明文保存于本机配置文件」。
pub fn protect(plain: &str) -> String {
    #[cfg(windows)]
    {
        if let Ok(cipher) = windows_dpapi::protect(plain.as_bytes()) {
            return format!(
                "{DPAPI_PREFIX}{}",
                base64::engine::general_purpose::STANDARD.encode(cipher)
            );
        }
        // DPAPI 不可用（例如服务账号没有用户配置）时退回明文，保证软件仍可用。
    }
    format!("{PLAIN_PREFIX}{plain}")
}

/// 解密；失败返回错误信息（不包含任何凭据内容）。
pub fn unprotect(token: &str) -> anyhow::Result<String> {
    let token = token.trim();
    if token.is_empty() {
        anyhow::bail!("凭据为空（请重新输入密码）");
    }
    if let Some(rest) = token.strip_prefix(PLAIN_PREFIX) {
        return Ok(rest.to_string());
    }
    if let Some(rest) = token.strip_prefix(DPAPI_PREFIX) {
        #[cfg(windows)]
        {
            let cipher = base64::engine::general_purpose::STANDARD
                .decode(rest.trim())
                .map_err(|e| anyhow::anyhow!("凭据内容已损坏（Base64 解码失败）：{e}"))?;
            let plain = windows_dpapi::unprotect(&cipher)
                .map_err(|e| anyhow::anyhow!("DPAPI 解密失败（凭据可能不是本机当前用户保存的）：{e}"))?;
            return String::from_utf8(plain)
                .map_err(|_| anyhow::anyhow!("解密结果不是合法的 UTF-8 文本"));
        }
        #[cfg(not(windows))]
        {
            let _ = rest;
            anyhow::bail!("该凭据由 Windows DPAPI 加密，当前平台无法解密，请重新输入密码");
        }
    }
    anyhow::bail!("无法识别的凭据格式（应以 dpapi: 或 plain: 开头）")
}

/// 当前平台是否支持系统级加密（Windows = true）。
pub fn is_available() -> bool {
    cfg!(windows)
}

/// Windows DPAPI 的最小绑定：只声明两个函数和 `LocalFree`。
#[cfg(windows)]
mod windows_dpapi {
    use std::ffi::c_void;
    use std::ptr;

    /// Win32 `DATA_BLOB`（crypt32 里的 `CRYPTOAPI_BLOB`）。
    #[repr(C)]
    struct DataBlob {
        cb_data: u32,
        pb_data: *mut u8,
    }

    #[link(name = "crypt32")]
    unsafe extern "system" {
        /// 用当前用户的 DPAPI 主密钥加密数据。
        fn CryptProtectData(
            p_data_in: *const DataBlob,
            sz_data_descr: *const u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt_struct: *mut c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;

        /// 解密同一用户加密的数据。
        fn CryptUnprotectData(
            p_data_in: *const DataBlob,
            ppsz_data_descr: *mut *mut u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt_struct: *mut c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        /// 释放 DPAPI 分配的输出缓冲区。
        fn LocalFree(h_mem: *mut c_void) -> *mut c_void;
    }

    /// 禁止弹出任何系统对话框：登录必须无声进行。
    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;

    /// 把 DPAPI 输出拷进 `Vec` 并释放系统内存。
    unsafe fn copy_and_free(blob: DataBlob) -> Vec<u8> {
        if blob.pb_data.is_null() || blob.cb_data == 0 {
            if !blob.pb_data.is_null() {
                LocalFree(blob.pb_data as *mut c_void);
            }
            return Vec::new();
        }
        let bytes = std::slice::from_raw_parts(blob.pb_data, blob.cb_data as usize).to_vec();
        LocalFree(blob.pb_data as *mut c_void);
        bytes
    }

    /// 用 DPAPI 加密；失败返回系统错误描述。
    pub(super) fn protect(plain: &[u8]) -> Result<Vec<u8>, String> {
        let input = DataBlob {
            cb_data: plain.len() as u32,
            pb_data: plain.as_ptr() as *mut u8,
        };
        let mut output = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };
        let ok = unsafe {
            CryptProtectData(
                &input,
                ptr::null(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(unsafe { copy_and_free(output) })
    }

    /// 用 DPAPI 解密；失败返回系统错误描述。
    pub(super) fn unprotect(cipher: &[u8]) -> Result<Vec<u8>, String> {
        let input = DataBlob {
            cb_data: cipher.len() as u32,
            pb_data: cipher.as_ptr() as *mut u8,
        };
        let mut output = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };
        let ok = unsafe {
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(unsafe { copy_and_free(output) })
    }
}
