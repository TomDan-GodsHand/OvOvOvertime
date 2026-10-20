//! DES（FIPS 46-3）标准实现 + CBC 模式 + PKCS#7 填充，纯 Rust，无外部 crate。
//!
//! 这里是 A8 登录所要求的「OpenSSL 兼容 DES」：
//! - 核心是 64 bit 分组的 16 轮 Feistel 网络（IP / E / S 盒 / P / IP⁻¹）；
//! - 外层用 CBC（前一密文块与当前明文块异或）；
//! - 填充是 PKCS#7，**总是**填充：即使明文长度已是 8 的倍数，也会补一整块 0x08。
//!   CryptoJS / OpenSSL 都是这个行为，不能省略。
//!
//! 密钥只有 64 bit，其中每字节最低位是奇偶校验位，DES 计算中会被 PC-1 丢弃。

// ---------------------------------------------------------------------------
// 置换表（FIPS 46-3），数字 1 表示输入的最左（最高）位。
// ---------------------------------------------------------------------------

/// 初始置换 IP。
const IP: [u8; 64] = [
    58, 50, 42, 34, 26, 18, 10, 2, //
    60, 52, 44, 36, 28, 20, 12, 4, //
    62, 54, 46, 38, 30, 22, 14, 6, //
    64, 56, 48, 40, 32, 24, 16, 8, //
    57, 49, 41, 33, 25, 17, 9, 1, //
    59, 51, 43, 35, 27, 19, 11, 3, //
    61, 53, 45, 37, 29, 21, 13, 5, //
    63, 55, 47, 39, 31, 23, 15, 7,
];

/// 逆初始置换 IP⁻¹。
const FP: [u8; 64] = [
    40, 8, 48, 16, 56, 24, 64, 32, //
    39, 7, 47, 15, 55, 23, 63, 31, //
    38, 6, 46, 14, 54, 22, 62, 30, //
    37, 5, 45, 13, 53, 21, 61, 29, //
    36, 4, 44, 12, 52, 20, 60, 28, //
    35, 3, 43, 11, 51, 19, 59, 27, //
    34, 2, 42, 10, 50, 18, 58, 26, //
    33, 1, 41, 9, 49, 17, 57, 25,
];

/// 扩展置换 E：32 bit → 48 bit（每轮把右半部分扩展后与子密钥异或）。
const E: [u8; 48] = [
    32, 1, 2, 3, 4, 5, //
    4, 5, 6, 7, 8, 9, //
    8, 9, 10, 11, 12, 13, //
    12, 13, 14, 15, 16, 17, //
    16, 17, 18, 19, 20, 21, //
    20, 21, 22, 23, 24, 25, //
    24, 25, 26, 27, 28, 29, //
    28, 29, 30, 31, 32, 1,
];

/// 轮函数末尾的 P 置换。
const P: [u8; 32] = [
    16, 7, 20, 21, //
    29, 12, 28, 17, //
    1, 15, 23, 26, //
    5, 18, 31, 10, //
    2, 8, 24, 14, //
    32, 27, 3, 9, //
    19, 13, 30, 6, //
    22, 11, 4, 25,
];

/// 密钥置换 PC-1：64 bit → 56 bit。
const PC1: [u8; 56] = [
    57, 49, 41, 33, 25, 17, 9, //
    1, 58, 50, 42, 34, 26, 18, //
    10, 2, 59, 51, 43, 35, 27, //
    19, 11, 3, 60, 52, 44, 36, //
    63, 55, 47, 39, 31, 23, 15, //
    7, 62, 54, 46, 38, 30, 22, //
    14, 6, 61, 53, 45, 37, 29, //
    21, 13, 5, 28, 20, 12, 4,
];

/// 压缩置换 PC-2：56 bit → 48 bit 子密钥。
const PC2: [u8; 48] = [
    14, 17, 11, 24, 1, 5, //
    3, 28, 15, 6, 21, 10, //
    23, 19, 12, 4, 26, 8, //
    16, 7, 27, 20, 13, 2, //
    41, 52, 31, 37, 47, 55, //
    30, 40, 51, 45, 33, 48, //
    44, 49, 39, 56, 34, 53, //
    46, 42, 50, 36, 29, 32,
];

/// 每轮对 C/D 两半的循环左移位数。
const SHIFTS: [u32; 16] = [1, 1, 2, 2, 2, 2, 2, 2, 1, 2, 2, 2, 2, 2, 2, 1];

/// 8 个 S 盒（S1..S8），每个 4 行 × 16 列，按行优先展平。
const SBOX: [[u8; 64]; 8] = [
    // S1
    [
        14, 4, 13, 1, 2, 15, 11, 8, 3, 10, 6, 12, 5, 9, 0, 7, //
        0, 15, 7, 4, 14, 2, 13, 1, 10, 6, 12, 11, 9, 5, 3, 8, //
        4, 1, 14, 8, 13, 6, 2, 11, 15, 12, 9, 7, 3, 10, 5, 0, //
        15, 12, 8, 2, 4, 9, 1, 7, 5, 11, 3, 14, 10, 0, 6, 13,
    ],
    // S2
    [
        15, 1, 8, 14, 6, 11, 3, 4, 9, 7, 2, 13, 12, 0, 5, 10, //
        3, 13, 4, 7, 15, 2, 8, 14, 12, 0, 1, 10, 6, 9, 11, 5, //
        0, 14, 7, 11, 10, 4, 13, 1, 5, 8, 12, 6, 9, 3, 2, 15, //
        13, 8, 10, 1, 3, 15, 4, 2, 11, 6, 7, 12, 0, 5, 14, 9,
    ],
    // S3
    [
        10, 0, 9, 14, 6, 3, 15, 5, 1, 13, 12, 7, 11, 4, 2, 8, //
        13, 7, 0, 9, 3, 4, 6, 10, 2, 8, 5, 14, 12, 11, 15, 1, //
        13, 6, 4, 9, 8, 15, 3, 0, 11, 1, 2, 12, 5, 10, 14, 7, //
        1, 10, 13, 0, 6, 9, 8, 7, 4, 15, 14, 3, 11, 5, 2, 12,
    ],
    // S4
    [
        7, 13, 14, 3, 0, 6, 9, 10, 1, 2, 8, 5, 11, 12, 4, 15, //
        13, 8, 11, 5, 6, 15, 0, 3, 4, 7, 2, 12, 1, 10, 14, 9, //
        10, 6, 9, 0, 12, 11, 7, 13, 15, 1, 3, 14, 5, 2, 8, 4, //
        3, 15, 0, 6, 10, 1, 13, 8, 9, 4, 5, 11, 12, 7, 2, 14,
    ],
    // S5
    [
        2, 12, 4, 1, 7, 10, 11, 6, 8, 5, 3, 15, 13, 0, 14, 9, //
        14, 11, 2, 12, 4, 7, 13, 1, 5, 0, 15, 10, 3, 9, 8, 6, //
        4, 2, 1, 11, 10, 13, 7, 8, 15, 9, 12, 5, 6, 3, 0, 14, //
        11, 8, 12, 7, 1, 14, 2, 13, 6, 15, 0, 9, 10, 4, 5, 3,
    ],
    // S6
    [
        12, 1, 10, 15, 9, 2, 6, 8, 0, 13, 3, 4, 14, 7, 5, 11, //
        10, 15, 4, 2, 7, 12, 9, 5, 6, 1, 13, 14, 0, 11, 3, 8, //
        9, 14, 15, 5, 2, 8, 12, 3, 7, 0, 4, 10, 1, 13, 11, 6, //
        4, 3, 2, 12, 9, 5, 15, 10, 11, 14, 1, 7, 6, 0, 8, 13,
    ],
    // S7
    [
        4, 11, 2, 14, 15, 0, 8, 13, 3, 12, 9, 7, 5, 10, 6, 1, //
        13, 0, 11, 7, 4, 9, 1, 10, 14, 3, 5, 12, 2, 15, 8, 6, //
        1, 4, 11, 13, 12, 3, 7, 14, 10, 15, 6, 8, 0, 5, 9, 2, //
        6, 11, 13, 8, 1, 4, 10, 7, 9, 5, 0, 15, 14, 2, 3, 12,
    ],
    // S8
    [
        13, 2, 8, 4, 6, 15, 11, 1, 10, 9, 3, 14, 5, 0, 12, 7, //
        1, 15, 13, 8, 10, 3, 7, 4, 12, 5, 6, 11, 0, 14, 9, 2, //
        7, 11, 4, 1, 9, 12, 14, 2, 0, 6, 10, 13, 15, 3, 5, 8, //
        2, 1, 14, 7, 4, 10, 8, 13, 15, 12, 9, 0, 3, 5, 6, 11,
    ],
];

// ---------------------------------------------------------------------------
// 基础位运算
// ---------------------------------------------------------------------------

/// 按 `table` 做位选择置换。
///
/// `input_bits` 是输入的位宽（16/32/48/56/64）；表中 1 表示最高位。
/// 输出位宽等于 `table.len()`，结果右对齐。
fn permute(input: u64, table: &[u8], input_bits: u32) -> u64 {
    let out_bits = table.len() as u32;
    let mut out = 0u64;
    for (i, &bit) in table.iter().enumerate() {
        let source_pos = input_bits - bit as u32; // 最高位在 input_bits-1
        let b = (input >> source_pos) & 1;
        out |= b << (out_bits - 1 - i as u32);
    }
    out
}

/// 由 8 字节密钥生成 16 个 48 bit 子密钥。
fn key_schedule(key: &[u8; 8]) -> [u64; 16] {
    // PC-1 把 64 bit（含奇偶校验位）压成 56 bit，再均分为 C、D 各 28 bit。
    let pc1 = permute(u64::from_be_bytes(*key), &PC1, 64);
    let mut c = ((pc1 >> 28) & 0x0fff_ffff) as u32;
    let mut d = (pc1 & 0x0fff_ffff) as u32;

    let mut subkeys = [0u64; 16];
    for (round, &shift) in SHIFTS.iter().enumerate() {
        // 28 bit 循环左移。
        c = ((c << shift) | (c >> (28 - shift))) & 0x0fff_ffff;
        d = ((d << shift) | (d >> (28 - shift))) & 0x0fff_ffff;
        // 拼回 56 bit，再用 PC-2 得到本轮 48 bit 子密钥。
        let cd = ((c as u64) << 28) | d as u64;
        subkeys[round] = permute(cd, &PC2, 56);
    }
    subkeys
}

/// 轮函数 f(R, K)：E 扩展 → 与子密钥异或 → S 盒代换 → P 置换。
fn feistel(r: u32, subkey: u64) -> u32 {
    let expanded = permute(r as u64, &E, 32) ^ subkey; // 48 bit

    // 8 个 6 bit 分组：首尾两位选行，中间四位选列。
    let mut s_out = 0u32;
    for (i, sbox) in SBOX.iter().enumerate() {
        let six = ((expanded >> (42 - 6 * i as u32)) & 0x3f) as usize;
        let row = ((six & 0x20) >> 4) | (six & 0x01);
        let col = (six >> 1) & 0x0f;
        s_out = (s_out << 4) | sbox[row * 16 + col] as u32;
    }

    permute(s_out as u64, &P, 32) as u32
}

/// 对单个 64 bit 分组做 DES 加/解密（由子密钥顺序决定方向）。
fn crypt_u64(block: u64, subkeys: &[u64; 16]) -> u64 {
    let ip = permute(block, &IP, 64);
    let mut l = (ip >> 32) as u32;
    let mut r = ip as u32;

    // 16 轮 Feistel：L(i) = R(i-1)，R(i) = L(i-1) ^ f(R(i-1), K(i))。
    for &subkey in subkeys {
        let next = l ^ feistel(r, subkey);
        l = r;
        r = next;
    }

    // 最后一轮后左右交换，再做 IP⁻¹。
    let preoutput = ((r as u64) << 32) | l as u64;
    permute(preoutput, &FP, 64)
}

/// 单块 ECB 加密（仅测试用；与标准向量对比）。
#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn encrypt_block(block: &[u8; 8], key: &[u8; 8]) -> [u8; 8] {
    let subkeys = key_schedule(key);
    crypt_u64(u64::from_be_bytes(*block), &subkeys).to_be_bytes()
}

/// 单块 ECB 解密（仅测试用）。
#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn decrypt_block(block: &[u8; 8], key: &[u8; 8]) -> [u8; 8] {
    let mut subkeys = key_schedule(key);
    subkeys.reverse();
    crypt_u64(u64::from_be_bytes(*block), &subkeys).to_be_bytes()
}

// ---------------------------------------------------------------------------
// CBC + PKCS#7
// ---------------------------------------------------------------------------

/// DES-CBC-PKCS7 加密。
///
/// 与 CryptoJS / OpenSSL 一致：无论明文长度如何都会填充，密文长度总是
/// `(plain.len() / 8 + 1) * 8`。
pub fn encrypt_cbc_pkcs7(plain: &[u8], key: &[u8; 8], iv: &[u8; 8]) -> Vec<u8> {
    let subkeys = key_schedule(key);

    // PKCS#7：填充字节数 n 满足 1 <= n <= 8，且每字节都等于 n。
    let pad = 8 - plain.len() % 8;
    let mut buf = Vec::with_capacity(plain.len() + pad);
    buf.extend_from_slice(plain);
    buf.resize(plain.len() + pad, pad as u8);

    let mut prev = u64::from_be_bytes(*iv);
    let mut out = Vec::with_capacity(buf.len());
    for chunk in buf.chunks_exact(8) {
        let block = u64::from_be_bytes(chunk.try_into().unwrap());
        // CBC：明文块先与前一密文块（首块为 IV）异或，再加密。
        let cipher = crypt_u64(block ^ prev, &subkeys);
        out.extend_from_slice(&cipher.to_be_bytes());
        prev = cipher;
    }
    out
}

/// DES-CBC-PKCS7 解密（测试与自检用）。
///
/// 校验 PKCS#7 填充后返回去掉填充的明文；密文长度或填充非法时 panic。
pub fn decrypt_cbc_pkcs7(cipher: &[u8], key: &[u8; 8], iv: &[u8; 8]) -> Vec<u8> {
    assert!(
        !cipher.is_empty() && cipher.len() % 8 == 0,
        "DES-CBC 密文长度必须是 8 的正整数倍，实际 {}",
        cipher.len()
    );

    let mut subkeys = key_schedule(key);
    subkeys.reverse(); // 解密即把子密钥顺序倒过来

    let mut prev = u64::from_be_bytes(*iv);
    let mut out = Vec::with_capacity(cipher.len());
    for chunk in cipher.chunks_exact(8) {
        let block = u64::from_be_bytes(chunk.try_into().unwrap());
        let plain = crypt_u64(block, &subkeys) ^ prev;
        out.extend_from_slice(&plain.to_be_bytes());
        prev = block;
    }

    // 去 PKCS#7 填充。
    let pad = *out.last().unwrap() as usize;
    assert!(pad >= 1 && pad <= 8, "PKCS#7 填充字节非法：{pad}");
    assert!(
        out[out.len() - pad..].iter().all(|&b| b == pad as u8),
        "PKCS#7 填充内容不一致"
    );
    out.truncate(out.len() - pad);
    out
}
