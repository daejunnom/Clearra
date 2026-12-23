use std::{fs, path::Path};

// These tests used to run in separate executables. Keep the native reference
// calls isolated from each other while pure Rust contracts run in parallel.
#[cfg(feature = "native-c-core")]
pub(super) fn native_execution_guard() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(super) fn workspace_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
}

pub(super) fn read_workspace_file(path: &str) -> String {
    fs::read_to_string(workspace_root().join(path))
        .unwrap_or_else(|error| panic!("failed to read {path}: {error}"))
}

pub(super) fn read_workspace_directory(path: &str) -> String {
    let root = workspace_root();
    let directory = root.join(path);
    let mut entries = fs::read_dir(&directory)
        .unwrap_or_else(|error| panic!("failed to read directory {path}: {error}"))
        .collect::<Result<Vec<_>, _>>()
        .unwrap_or_else(|error| panic!("failed to enumerate directory {path}: {error}"));
    entries.sort_by_key(|entry| entry.path());

    let mut text = String::new();
    for entry in entries {
        let entry_path = entry.path();
        if entry_path.is_dir() {
            let relative = entry_path
                .strip_prefix(root)
                .expect("workspace child")
                .to_string_lossy()
                .replace('\\', "/");
            text.push_str(&read_workspace_directory(&relative));
        } else {
            text.push_str(&fs::read_to_string(&entry_path).unwrap_or_else(|error| {
                panic!("failed to read {}: {error}", entry_path.display())
            }));
            text.push('\n');
        }
    }
    text
}

pub(super) fn read_workspace_responsibility(path: &str) -> String {
    let root = workspace_root();
    let relative_path = Path::new(path);
    let mut text = fs::read_to_string(root.join(relative_path))
        .unwrap_or_else(|error| panic!("failed to read {path}: {error}"));
    let parent = relative_path.parent().unwrap_or_else(|| Path::new(""));
    let stem = relative_path
        .file_stem()
        .and_then(|value| value.to_str())
        .expect("responsibility file stem");

    for suffix in ["functions", "types", "impls", "methods", "api"] {
        let companion = parent.join(format!("{stem}_{suffix}"));
        if root.join(&companion).is_dir() {
            text.push('\n');
            text.push_str(&read_workspace_directory(
                &companion.to_string_lossy().replace('\\', "/"),
            ));
        }
    }
    text
}

pub(super) fn read_workspace_contract_surface(path: &str) -> String {
    let root = workspace_root();
    let relative_path = Path::new(path);
    let mut text = read_workspace_responsibility(path);
    let file_name = relative_path
        .file_name()
        .and_then(|value| value.to_str())
        .expect("contract file name");

    if file_name == "lib.rs" || file_name == "mod.rs" {
        let parent = relative_path.parent().unwrap_or_else(|| Path::new(""));
        text.push('\n');
        text.push_str(&read_workspace_directory(
            &parent.to_string_lossy().replace('\\', "/"),
        ));
    }

    if relative_path.extension().and_then(|value| value.to_str()) == Some("rs") {
        let parent = relative_path.parent().unwrap_or_else(|| Path::new(""));
        let stem = relative_path
            .file_stem()
            .and_then(|value| value.to_str())
            .expect("Rust contract stem");
        for suffix in ["tests", "contract_tests"] {
            let test_file = parent.join(format!("{stem}_{suffix}.rs"));
            if root.join(&test_file).is_file() {
                text.push('\n');
                text.push_str(&read_workspace_responsibility(
                    &test_file.to_string_lossy().replace('\\', "/"),
                ));
            }
        }
    }

    if relative_path.extension().and_then(|value| value.to_str()) == Some("ps1") {
        let parent = relative_path.parent().unwrap_or_else(|| Path::new(""));
        let stem = relative_path
            .file_stem()
            .and_then(|value| value.to_str())
            .expect("PowerShell contract stem");
        let mut entries = fs::read_dir(root.join(parent))
            .expect("PowerShell contract directory")
            .collect::<Result<Vec<_>, _>>()
            .expect("PowerShell contract entries");
        entries.sort_by_key(|entry| entry.path());
        for entry in entries {
            let entry_name = entry.file_name().to_string_lossy().to_string();
            if !entry_name.starts_with(&format!("{stem}."))
                && !entry_name.starts_with(&format!("{stem}_"))
            {
                continue;
            }
            let companion = parent.join(&entry_name);
            text.push('\n');
            if entry.path().is_dir() {
                text.push_str(&read_workspace_directory(
                    &companion.to_string_lossy().replace('\\', "/"),
                ));
            } else {
                text.push_str(&read_workspace_responsibility(
                    &companion.to_string_lossy().replace('\\', "/"),
                ));
            }
        }
    }
    text
}
