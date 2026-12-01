//! Paths passed to shells should use ordinary filesystem syntax when possible.
use std::path::Path;

pub fn shell_path(path: &Path) -> String {
    let path = path.to_string_lossy().into_owned();
    #[cfg(windows)]
    if let Some(rest) = path.strip_prefix(r"\\?\") {
        let ordinary = if let Some(unc) = rest.strip_prefix(r"UNC\") {
            format!(r"\\{unc}")
        } else if rest.as_bytes().get(1) == Some(&b':') {
            rest.to_owned()
        } else {
            return path;
        };
        // Extended syntax is still needed for long paths and special names.
        if ordinary.encode_utf16().count() < 260
            && !ordinary.split('\\').any(|part| part.ends_with(['.', ' ']))
        {
            return ordinary;
        }
    }
    path
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[test]
    fn ordinary_drive_and_unc_paths_preserve_long_paths() {
        for (input, expected) in [
            (r"\\?\D:\Github\wmux", r"D:\Github\wmux"),
            (r"\\?\UNC\server\share\project", r"\\server\share\project"),
            (r"D:\Github\wmux", r"D:\Github\wmux"),
            (r"\\?\D:\special.\project", r"\\?\D:\special.\project"),
        ] {
            assert_eq!(shell_path(Path::new(input)), expected);
        }
        let long = format!(r"\\?\D:\{}", "a".repeat(260));
        assert_eq!(shell_path(Path::new(&long)), long);
    }
}
