fn main() {
    let manifest_dir = std::path::PathBuf::from(
        std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set"),
    );
    let rc_path = manifest_dir.join("..").join("resources").join("app.rc");

    println!("cargo:rerun-if-changed={}", rc_path.display());
    println!(
        "cargo:rerun-if-changed={}",
        manifest_dir.join("..").join("resources").join("app.manifest").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        manifest_dir.join("..").join("resources").join("icon_dark.ico").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        manifest_dir.join("..").join("resources").join("icon_light.ico").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        manifest_dir.join("..").join("resources").join("resource.h").display()
    );

    #[cfg(target_os = "windows")]
    {
        embed_resource::compile(&rc_path, embed_resource::NONE)
            .manifest_required()
            .unwrap();
    }
}
