fn main() {
    let manifest_dir = std::path::PathBuf::from(
        std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set"),
    );
    let resources_dir = manifest_dir
        .join("..")
        .join("..")
        .join("..")
        .join("resources");
    let rc_path = resources_dir.join("app.rc");

    println!("cargo:rerun-if-changed={}", rc_path.display());
    println!(
        "cargo:rerun-if-changed={}",
        resources_dir.join("app.manifest").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        resources_dir.join("icon_dark.ico").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        resources_dir.join("icon_light.ico").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        resources_dir.join("resource.h").display()
    );

    #[cfg(target_os = "windows")]
    {
        embed_resource::compile(&rc_path, embed_resource::NONE)
            .manifest_required()
            .unwrap();
    }
}
