#![allow(clippy::unusual_byte_groupings)]
use std::env;

fn have_min_max_version() -> bool {
    if let Ok(version) = env::var("DEP_OPENSSL_VERSION_NUMBER") {
        let version = u64::from_str_radix(&version, 16).unwrap();

        if version >= 0x1_01_00_00_0 {
            return true;
        }
    }

    if let Ok(version) = env::var("DEP_OPENSSL_LIBRESSL_VERSION_NUMBER") {
        let version = u64::from_str_radix(&version, 16).unwrap();

        if version >= 0x2_06_01_00_0 {
            return true;
        }
    }

    false
}

// Picacho patch 0003: Encrypted ClientHello came with OpenSSL 4.0. LibreSSL,
// BoringSSL and AWS-LC don't have these functions, and a build may leave them
// out (OPENSSL_NO_ECH), which openssl-sys doesn't pass on.
fn have_ech() -> bool {
    let set = |name: &str| env::var_os(name).is_some();
    if set("DEP_OPENSSL_LIBRESSL_VERSION_NUMBER")
        || set("DEP_OPENSSL_BORINGSSL")
        || set("DEP_OPENSSL_AWSLC")
    {
        return false;
    }
    let version = env::var("DEP_OPENSSL_VERSION_NUMBER")
        .ok()
        .and_then(|v| u64::from_str_radix(&v, 16).ok());
    if version.map_or(true, |v| v < 0x4_00_00_00_0) {
        return false;
    }
    let include = env::var_os("DEP_OPENSSL_INCLUDE").unwrap_or_else(|| "/usr/include".into());
    !env::split_paths(&include).any(|dir| {
        std::fs::read_to_string(dir.join("openssl/configuration.h"))
            .is_ok_and(|header| header.contains("define OPENSSL_NO_ECH\n"))
    })
}

fn main() {
    println!("cargo::rustc-check-cfg=cfg(have_min_max_version)");
    println!("cargo::rustc-check-cfg=cfg(have_ech)");
    if have_ech() {
        println!("cargo:rustc-cfg=have_ech");
    }
    if have_min_max_version() {
        println!("cargo:rustc-cfg=have_min_max_version");
    }
}
