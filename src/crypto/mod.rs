//! A8（致远）登录密码加密算法的纯 Rust 实现。
//!
//! 服务端登录表单要求 `login_password` 字段是：
//!
//! ```js
//! CryptoJS.DES.encrypt(CryptoJS.enc.Utf8.parse(password), seed).toString()
//! ```
//!
//! 也就是 OpenSSL 兼容的 DES-CBC：
//! - 用 EVP_BytesToKey(MD5) 从 `seed` 派生 8 字节 key 和 8 字节 IV，随机 8 字节 salt；
//! - 输出 = base64("Salted__" || salt || DES-CBC-PKCS7(password))。
//!
//! 对外只需 `signature(password, seed) -> String`。

pub mod des;
pub mod md5;

use base64::Engine as _;

/// OpenSSL 风格 8 字节 magic 前缀。
const SALTED_PREFIX: &[u8; 8] = b"Salted__";

/// 把明文密码加密成 A8 登录表单需要的 `login_password` 值。
pub fn signature(password: &str, seed: &str) -> String {
    let salt = random_salt();
    let (key, iv) = derive_key_iv(seed.as_bytes(), &salt);
    let cipher = des::encrypt_cbc_pkcs7(password.as_bytes(), &key, &iv);

    let mut out = Vec::with_capacity(16 + cipher.len());
    out.extend_from_slice(SALTED_PREFIX);
    out.extend_from_slice(&salt);
    out.extend_from_slice(&cipher);

    base64::engine::general_purpose::STANDARD.encode(out)
}

/// OpenSSL `EVP_BytesToKey`（MD5，无 count）：D1 = MD5(pass || salt)，
/// DES 需要 8 字节 key + 8 字节 IV，D1 的 16 字节刚好够用。
pub fn derive_key_iv(passphrase: &[u8], salt: &[u8; 8]) -> ([u8; 8], [u8; 8]) {
    let mut input = Vec::with_capacity(passphrase.len() + salt.len());
    input.extend_from_slice(passphrase);
    input.extend_from_slice(salt);
    let d1 = md5::md5(&input);

    let mut key = [0u8; 8];
    let mut iv = [0u8; 8];
    key.copy_from_slice(&d1[0..8]);
    iv.copy_from_slice(&d1[8..16]);
    (key, iv)
}

fn random_salt() -> [u8; 8] {
    use rand::RngCore;
    let mut salt = [0u8; 8];
    rand::thread_rng().fill_bytes(&mut salt);
    salt
}
