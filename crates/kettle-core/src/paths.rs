use anyhow::{Result, bail};
use std::path::{Component, Path, PathBuf};

/// Accept only paths that stay inside the install folder on every platform.
pub(crate) fn safe_path(name: &str) -> Result<PathBuf> {
    let normal = name.replace('\\', "/");
    let mut path = PathBuf::new();
    for part in normal.split('/').filter(|p| !p.is_empty() && *p != ".") {
        let single = matches!(
            Path::new(part).components().collect::<Vec<_>>()[..],
            [Component::Normal(_)]
        );
        // On Windows a colon can name a drive or a hidden data stream.
        if !single || part.contains('\0') || (cfg!(windows) && part.contains(':')) {
            bail!("refusing unsafe file path {name:?}");
        }
        path.push(part);
    }
    if path.as_os_str().is_empty() || normal.starts_with('/') {
        bail!("refusing unsafe file path {name:?}");
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_paths_that_escape() {
        for bad in [
            "../x",
            "a/../../x",
            "/etc/passwd",
            "\\\\host\\x",
            "",
            ".",
            "a\0b",
        ] {
            assert!(safe_path(bad).is_err(), "{bad:?} was accepted");
        }
        assert_eq!(safe_path("./a//b").unwrap(), Path::new("a").join("b"));
    }
}
