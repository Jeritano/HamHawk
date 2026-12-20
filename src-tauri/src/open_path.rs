//! Open HamHawk's own folders and files (exports, recordings) in the OS file
//! manager / default app. Replaces tauri-plugin-opener, which HamHawk only used
//! for this.
//!
//! Only paths inside HamHawk's data folder or the configured recordings folder
//! are accepted, so a compromised frontend can't use this to launch arbitrary
//! files or applications. Inside those roots, plain folders and HamHawk's own
//! file types open; anything else (including bundles such as `.app`) is only
//! revealed in the file manager, never launched.

use std::path::{Path, PathBuf};

/// File types HamHawk writes and that are safe to hand to the default app.
const OPENABLE_EXTS: &[&str] = &["csv", "adi", "adif", "wav"];

#[derive(Debug, PartialEq)]
pub enum Action {
    /// Open the folder or file with its default application.
    Open(PathBuf),
    /// Show the item selected in the file manager without opening it.
    Reveal(PathBuf),
}

/// Decide what to do with `path`, or refuse it if it lies outside `roots`.
pub fn resolve(path: &str, roots: &[PathBuf]) -> Result<Action, String> {
    let p = Path::new(path);
    if !p.is_absolute() {
        return Err("path must be absolute".into());
    }
    // canonicalize resolves `..` and symlinks, so neither can escape a root.
    let target = p.canonicalize().map_err(|_| "path not found".to_string())?;
    let inside = roots
        .iter()
        .filter_map(|r| r.canonicalize().ok())
        .any(|root| target.starts_with(&root));
    if !inside {
        return Err("path is outside HamHawk's folders".into());
    }
    let ext = target
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase());
    let openable = if target.is_dir() {
        // A directory with an extension may be a bundle (.app etc.) that `open`
        // would launch.
        ext.is_none()
    } else {
        ext.as_deref().is_some_and(|e| OPENABLE_EXTS.contains(&e))
    };
    Ok(if openable { Action::Open(target) } else { Action::Reveal(target) })
}

/// Carry out `action` with the platform's file manager.
pub fn launch(action: &Action) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("/usr/bin/open");
        match action {
            Action::Open(p) => c.arg(p),
            Action::Reveal(p) => c.arg("-R").arg(p),
        };
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("explorer");
        match action {
            Action::Open(p) => c.arg(p),
            Action::Reveal(p) => c.arg(format!("/select,{}", p.display())),
        };
        c
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        match action {
            Action::Open(p) => c.arg(p),
            // xdg-open can't select an item; open its folder instead.
            Action::Reveal(p) => c.arg(p.parent().unwrap_or(p)),
        };
        c
    };
    let status = cmd.status().map_err(|e| e.to_string())?;
    // explorer.exe reports a non-zero code even on success.
    if status.success() || cfg!(target_os = "windows") {
        Ok(())
    } else {
        Err(format!("could not open path ({status})"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("hamhawk-open-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn opens_folders_and_own_files_inside_root() {
        let root = scratch("inside");
        fs::create_dir_all(root.join("exports")).unwrap();
        fs::write(root.join("exports/log.csv"), "x").unwrap();
        fs::write(root.join("rec.WAV"), "x").unwrap();
        let roots = [root.clone()];
        let r = |p: PathBuf| resolve(p.to_str().unwrap(), &roots).unwrap();
        assert!(matches!(r(root.join("exports")), Action::Open(_)));
        assert!(matches!(r(root.join("exports/log.csv")), Action::Open(_)));
        assert!(matches!(r(root.join("rec.WAV")), Action::Open(_)));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn only_reveals_other_files_and_bundles() {
        let root = scratch("reveal");
        fs::write(root.join("evil.command"), "x").unwrap();
        fs::write(root.join("noext"), "x").unwrap();
        fs::create_dir_all(root.join("Thing.app")).unwrap();
        let roots = [root.clone()];
        for name in ["evil.command", "noext", "Thing.app"] {
            let a = resolve(root.join(name).to_str().unwrap(), &roots).unwrap();
            assert!(matches!(a, Action::Reveal(_)), "{name} should only be revealed");
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn refuses_paths_outside_roots() {
        let root = scratch("root");
        let other = scratch("other");
        fs::write(other.join("log.csv"), "x").unwrap();
        let roots = [root.clone()];
        // Plain outside path.
        assert!(resolve(other.join("log.csv").to_str().unwrap(), &roots).is_err());
        // `..` traversal out of the root.
        let sneaky = root.join("..").join(other.file_name().unwrap()).join("log.csv");
        assert!(resolve(sneaky.to_str().unwrap(), &roots).is_err());
        // Relative and missing paths.
        assert!(resolve("log.csv", &roots).is_err());
        assert!(resolve(root.join("missing.csv").to_str().unwrap(), &roots).is_err());
        fs::remove_dir_all(&root).unwrap();
        fs::remove_dir_all(&other).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlink_escaping_root() {
        let root = scratch("link");
        let other = scratch("target");
        fs::write(other.join("log.csv"), "x").unwrap();
        std::os::unix::fs::symlink(other.join("log.csv"), root.join("log.csv")).unwrap();
        let roots = [root.clone()];
        assert!(resolve(root.join("log.csv").to_str().unwrap(), &roots).is_err());
        fs::remove_dir_all(&root).unwrap();
        fs::remove_dir_all(&other).unwrap();
    }
}
