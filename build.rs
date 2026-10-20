//! Git-derived application version and generated Windows resources.
#[path = "scripts/version.rs"]
mod version;

fn main() {
    use std::{env, fs, path::PathBuf};
    for path in [
        "build.rs",
        "scripts/version.rs",
        "assets/app.rc",
        "assets/icon.ico",
        "assets/app.manifest",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    for name in [
        "OVOV_RELEASE_BUILD",
        "OVOV_RELEASE_TAG",
        "OVOV_DEVELOPMENT_BUILD",
    ] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest directory"));
    version::watch_git(&root);
    let strict = env::var("OVOV_RELEASE_BUILD").as_deref() == Ok("1");
    let expected = env::var("OVOV_RELEASE_TAG").ok();
    let development = env::var("OVOV_DEVELOPMENT_BUILD").as_deref() == Ok("1");
    let tag = version::resolve(&root, strict, expected.as_deref(), development)
        .unwrap_or_else(|err| panic!("version: {err}"));
    println!("cargo:rustc-env=OVOV_VERSION_TAG={tag}");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let numbers = version::parse_tag(&tag)
        .map(|value| value.numbers)
        .unwrap_or([0, 1, 0]);
    let numeric = format!("{},{},{},0", numbers[0], numbers[1], numbers[2]);
    let manifest_version = numeric.replace(',', ".");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("output directory"));
    let manifest_path = out.join("app.manifest");
    let manifest = fs::read_to_string(root.join("assets/app.manifest"))
        .expect("read manifest template")
        .replace("@VERSION_QUAD@", &manifest_version);
    fs::write(&manifest_path, manifest).expect("write generated manifest");
    let resource = fs::read_to_string(root.join("assets/app.rc"))
        .expect("read resource template")
        .replace("@VERSION_NUMERIC@", &numeric)
        .replace("@VERSION_TAG@", &tag)
        .replace(
            "@ICON_PATH@",
            &root
                .join("assets/icon.ico")
                .to_string_lossy()
                .replace('\\', "/"),
        )
        .replace(
            "@MANIFEST_PATH@",
            &manifest_path.to_string_lossy().replace('\\', "/"),
        );
    let resource_path = out.join("app.rc");
    fs::write(&resource_path, resource).expect("write generated resources");
    if let Err(err) =
        embed_resource::compile(&resource_path, embed_resource::NONE).manifest_required()
    {
        if strict {
            panic!("release must embed Windows version/icon/manifest resources: {err}");
        }
        println!("cargo:warning=Windows resources could not be embedded: {err}");
    }
}
