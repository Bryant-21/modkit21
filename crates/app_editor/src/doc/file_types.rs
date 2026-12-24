use std::path::Path;

pub const NIF_LIKE_EXTENSIONS: [&str; 3] = ["nif", "bto", "btr"];
pub const NIF_LIKE_FILTER: (&str, &[&str]) = ("NIF/BTO/BTR files", &NIF_LIKE_EXTENSIONS);

pub fn is_nif_like_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| NIF_LIKE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nif_like_is_case_insensitive() {
        assert!(is_nif_like_path(Path::new("a/B.NIF")));
        assert!(is_nif_like_path(Path::new("x.btr")));
        assert!(!is_nif_like_path(Path::new("x.dds")));
        assert!(!is_nif_like_path(Path::new("nif")));
    }
}
