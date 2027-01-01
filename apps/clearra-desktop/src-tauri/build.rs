fn main() {
    assert_ne!(
        cfg!(feature = "source-cli"),
        cfg!(feature = "prebuilt-cli"),
        "select exactly one desktop CLI provider"
    );
    if cfg!(feature = "prebuilt-cli") {
        println!("cargo:rerun-if-env-changed=CLEARRA_DESKTOP_CLI_LINK");
        let root = std::path::PathBuf::from(
            std::env::var_os("CLEARRA_DESKTOP_CLI_LINK").expect("missing verified CLI product"),
        );
        assert!(root.is_absolute() && root.join("manifest.json").is_file());
        let direct = root.join("direct");
        let deps = root.join("deps");
        for name in ["libclearra_cli.rlib", "libclearra_gui_host.rlib"] {
            assert!(
                direct.join(name).is_file(),
                "missing product library {name}"
            );
        }
        assert!(deps.is_dir());
        println!("cargo:rerun-if-changed={}", root.display());
        println!("cargo:rustc-link-search=crate={}", direct.display());
        println!("cargo:rustc-link-search=dependency={}", deps.display());
    }
    tauri_build::build();
}
