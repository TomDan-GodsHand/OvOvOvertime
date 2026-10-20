//! A8 登录加密所需 MD5 / DES 的测试。
//!
//! 说明：本项目是 GUI 二进制程序，最终 crate 根由主程序负责；为了让本测试
//! 不依赖 crate 根的具体组织（lib 还是 bin），这里用 `#[path]` 直接把
//! `src/crypto/md5.rs` 与 `src/crypto/des.rs` 编译进测试 crate——被测代码
//! 仍是交付的真实源码，同时可以访问 des.rs 里 `#[cfg(test)]` 的单块辅助函数。
//!
//! 覆盖：
//! 1. MD5 RFC 1321 标准向量、UTF-8 中文、填充边界（55/56/57/63/64/65 字节）；
//! 2. DES 标准单块向量（85E813540F0AB405）；
//! 3. DES-CBC-PKCS7 的长度语义与往返；
//! 4. 与 OA 页面原版 CryptoJS v3.1 的互操作（固定 salt，双向比对）。

#[path = "../src/crypto/md5.rs"]
mod md5;

#[path = "../src/crypto/des.rs"]
mod des;

// ---------------------------------------------------------------------------
// 小工具
// ---------------------------------------------------------------------------

fn hex_encode(data: &[u8]) -> String {
    let mut s = String::with_capacity(data.len() * 2);
    for b in data {
        s.push(char::from_digit((b >> 4) as u32, 16).unwrap());
        s.push(char::from_digit((b & 0x0f) as u32, 16).unwrap());
    }
    s
}

fn hex_decode(s: &str) -> Vec<u8> {
    assert!(s.len() % 2 == 0, "十六进制长度必须为偶数: {s}");
    s.as_bytes()
        .chunks_exact(2)
        .map(|pair| {
            let hi = (pair[0] as char).to_digit(16).expect("非法十六进制");
            let lo = (pair[1] as char).to_digit(16).expect("非法十六进制");
            ((hi << 4) | lo) as u8
        })
        .collect()
}

/// 复刻 EVP_BytesToKey（MD5，无 count）：D1 = MD5(seed || salt)，key = D1[0..8]，IV = D1[8..16]。
fn derive_key_iv(seed: &[u8], salt: &[u8; 8]) -> ([u8; 8], [u8; 8]) {
    let mut input = seed.to_vec();
    input.extend_from_slice(salt);
    let d1 = md5::md5(&input);

    let mut key = [0u8; 8];
    let mut iv = [0u8; 8];
    key.copy_from_slice(&d1[0..8]);
    iv.copy_from_slice(&d1[8..16]);
    (key, iv)
}

// ---------------------------------------------------------------------------
// 1. MD5
// ---------------------------------------------------------------------------

#[test]
fn md5_rfc1321_vectors() {
    let vectors: &[(&[u8], &str)] = &[
        (b"", "d41d8cd98f00b204e9800998ecf8427e"),
        (b"a", "0cc175b9c0f1b6a831c399e269772661"),
        (b"abc", "900150983cd24fb0d6963f7d28e17f72"),
        (b"message digest", "f96b697d7cb7938d525a2f31aaf161d0"),
        (
            b"abcdefghijklmnopqrstuvwxyz",
            "c3fcd3d76192e4007dfb496cca67e13b",
        ),
        (
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
            "d174ab98d277d9f5a5611c2c9f419d9f",
        ),
        (
            b"12345678901234567890123456789012345678901234567890123456789012345678901234567890",
            "57edf4a22be3c955ac49da2e2107b67a",
        ),
    ];

    for (input, expected) in vectors {
        assert_eq!(md5::md5_hex(input), *expected, "MD5({input:?}) 不匹配");
    }
}

#[test]
fn md5_utf8_chinese_matches_node_crypto() {
    // 参考值：node -e "console.log(crypto.createHash('md5').update('中文测试').digest('hex'))"
    assert_eq!(
        md5::md5_hex("中文测试".as_bytes()),
        "089b4943ea034acfa445d050c7913e55"
    );
}

#[test]
fn md5_padding_boundaries_match_node_crypto() {
    // 55/56/57 跨过「长度字段前剩 8 字节」的边界；63/64/65 跨过分组边界；
    // 1000 字节覆盖多分组。参考值均由 node crypto 生成。
    let cases: &[(usize, &str)] = &[
        (55, "ef1772b6dff9a122358552954ad0df65"),
        (56, "3b0c8ac703f828b04c6c197006d17218"),
        (57, "652b906d60af96844ebd21b674f35e93"),
        (63, "b06521f39153d618550606be297466d5"),
        (64, "014842d480b571495a4a0363793f7367"),
        (65, "c743a45e0d2e6a95cb859adae0248435"),
        (1000, "cabe45dcc9ae5b66ba86600cca6b8ba8"),
    ];

    for &(len, expected) in cases {
        let data = vec![b'a'; len];
        assert_eq!(
            md5::md5_hex(&data),
            expected,
            "MD5(('a')*{len}) 不匹配"
        );
    }
}

// ---------------------------------------------------------------------------
// 2. DES 标准向量
// ---------------------------------------------------------------------------

#[test]
fn des_standard_single_block_vector() {
    // FIPS 46-3 / 经典教科书向量：
    // key = 133457799BBCDFF1, plaintext = 0123456789ABCDEF, ciphertext = 85E813540F0AB405
    let key: [u8; 8] = hex_decode("133457799BBCDFF1").try_into().unwrap();
    let plain: [u8; 8] = hex_decode("0123456789ABCDEF").try_into().unwrap();

    let cipher = des::encrypt_block(&plain, &key);
    assert_eq!(hex_encode(&cipher).to_uppercase(), "85E813540F0AB405");

    let back = des::decrypt_block(&cipher, &key);
    assert_eq!(back, plain, "单块解密应还原明文");
}

// ---------------------------------------------------------------------------
// 3. CBC + PKCS#7
// ---------------------------------------------------------------------------

#[test]
fn des_cbc_pkcs7_roundtrip_and_lengths() {
    let key = [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef];
    let iv = [0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54, 0x32, 0x10];

    for len in [0usize, 1, 7, 8, 9, 15, 16, 17, 23, 24, 64, 100] {
        let plain: Vec<u8> = (0..len).map(|i| (i * 7 + 13) as u8).collect();
        let cipher = des::encrypt_cbc_pkcs7(&plain, &key, &iv);

        // PKCS#7 总是填充：密文长度 = 向上取整((len+1)/8)*8
        assert_eq!(
            cipher.len(),
            (len / 8 + 1) * 8,
            "len={len} 时密文长度不符合 PKCS#7 总是填充的规则"
        );
        assert_eq!(
            des::decrypt_cbc_pkcs7(&cipher, &key, &iv),
            plain,
            "len={len} 往返失败"
        );
    }
}

#[test]
fn des_cbc_pkcs7_pads_exact_blocks() {
    let key = [0u8; 8];
    let iv = [0u8; 8];

    // 8 字节明文也要补满一整块 0x08。
    let cipher = des::encrypt_cbc_pkcs7(b"12345678", &key, &iv);
    assert_eq!(cipher.len(), 16);

    // 16 字节明文补 0x08 * 8，密文 24 字节。
    let cipher = des::encrypt_cbc_pkcs7(b"0123456789abcdef", &key, &iv);
    assert_eq!(cipher.len(), 24);
}

// ---------------------------------------------------------------------------
// 4. 与 CryptoJS v3.1（OA 页面原版）互操作
// ---------------------------------------------------------------------------

/// 由 CryptoJS 以随机 salt 生成、再用本实现解密的固定测试向量。
/// 生成方式：CryptoJS.DES.encrypt(CryptoJS.enc.Utf8.parse(password), seed).toString()
/// 字段依次为：password, seed, salt(hex), ciphertext(hex，不含 Salted__ 与 salt)。
const CRYPTOJS_VECTORS: &[(&str, &str, &str, &str)] = &[
    (
        "secret123",
        "-1018908807",
        "a1e4cc37016b7228",
        "731bf0dd5a7b479037a0723c6f9c1dc3",
    ),
    (
        "P@ssw0rd !#$%^&*()_+-=",
        "-1018908807",
        "851f864bf59eaee3",
        "17cb5db4eda3ce45e2e2a0526d6cc2f25d9ce0b872fe95cf",
    ),
    (
        "中文密码测试",
        "-1018908807",
        "134f80c70cb577d4",
        "f55fcb9d7b515490412e81545b28d57dfebbd9e122452889",
    ),
    (
        "0123456789ABCDEF",
        "-1018908807",
        "18f6cc14e7237a3d",
        "563710ce3803992f0f80469c897e7c6de3f80943dceed6ec",
    ),
    (
        "The quick brown fox jumps over the lazy dog 0123456789",
        "1234567890",
        "dc0a00474de1f0ed",
        "80c9cf066a08ef491c80f53c131f90c4f5b2e88873e20d67ff7c77fdb517532f\
         bea2d366019aa847b051bd837bc1ae8dc310129ab6c9b196",
    ),
    (
        "长密码测试：这是一段超过十六字节的中文密码，用来验证多块 PKCS7 填充。",
        "-1018908807",
        "6c910bfa8312c344",
        "da29f73761af05be1a00ae7285443888bea7655329564e375f7b2f1844828892\
         74708ed0eafeca9632c7c917f4501fefe618928004484969c8bc52cba8ba63de\
         f5ba364a9552ed8521bca65b3ce8052fa17bc0acb43193f0f7be056a64c99897\
         29e9dd5eb2fbccd8",
    ),
    ("", "-1018908807", "3258ebbbf034c482", "1de107fd0a3004f2"),
    (
        "12345678",
        "99",
        "e790fa4b2b6fa279",
        "10364b5cbe5c4a8c70d160a84edb3218",
    ),
    // 非 ASCII seed 也照 UTF-8 字节参与 MD5；真实 A8 seed 是 '-1018908807' 这类
    // ASCII 数字串，此条只用于说明边界行为。
    (
        "边界seed",
        "种子-中文",
        "bc5838e1f5430cc4",
        "7ca3f4dae0d9226f40cf238cfc9835e1",
    ),
];

#[test]
fn crypto_js_ciphertexts_decrypt_correctly() {
    for (password, seed, salt_hex, cipher_hex) in CRYPTOJS_VECTORS {
        let salt: [u8; 8] = hex_decode(salt_hex).try_into().unwrap();
        let cipher = hex_decode(cipher_hex);
        let (key, iv) = derive_key_iv(seed.as_bytes(), &salt);

        let plain = des::decrypt_cbc_pkcs7(&cipher, &key, &iv);
        assert_eq!(
            String::from_utf8(plain).unwrap(),
            *password,
            "CryptoJS 密文解密失败: password={password:?}, seed={seed:?}"
        );
    }
}

#[test]
fn rust_ciphertexts_match_crypto_js() {
    for (password, seed, salt_hex, cipher_hex) in CRYPTOJS_VECTORS {
        let salt: [u8; 8] = hex_decode(salt_hex).try_into().unwrap();
        let (key, iv) = derive_key_iv(seed.as_bytes(), &salt);

        // 同一 key/IV 下，本实现的密文应与 CryptoJS 逐字节一致。
        let cipher = des::encrypt_cbc_pkcs7(password.as_bytes(), &key, &iv);
        assert_eq!(
            hex_encode(&cipher),
            *cipher_hex,
            "本实现密文与 CryptoJS 不一致: password={password:?}, seed={seed:?}"
        );
    }
}

#[test]
fn key_and_iv_derivation_matches_crypto_js_openssl_kdf() {
    // seed='-1018908807', salt=a1e4cc37016b7228 时 CryptoJS 的 key/IV。
    let salt: [u8; 8] = hex_decode("a1e4cc37016b7228").try_into().unwrap();
    let (key, iv) = derive_key_iv(b"-1018908807", &salt);
    assert_eq!(hex_encode(&key), "43f97fa539f94090");
    assert_eq!(hex_encode(&iv), "ee8ad89f22b8ae5a");
}
