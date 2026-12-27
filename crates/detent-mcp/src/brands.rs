//! Saved brand kits: `<config>/detent/brands/<name>.json`
//! (`DETENT_BRAND_DIR` to move them).

use std::path::{Path, PathBuf};

use detent_core::brand::{BrandKit, valid_name};
use serde::Serialize;

/// The folder kits are saved in.
pub fn brand_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("DETENT_BRAND_DIR") {
        return PathBuf::from(d);
    }
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        home().map(|h| h.join("Library").join("Application Support"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| home().map(|h| h.join(".config")))
    };
    base.unwrap_or_else(std::env::temp_dir)
        .join("detent")
        .join("brands")
}

/// One saved kit.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct KitInfo {
    /// Name to pass as `brand`.
    pub name: String,
    /// The kit's description.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// File.
    pub path: String,
}

/// Saves `kit` as `name` in `dir`.
pub fn save_in(dir: &Path, name: &str, kit: &BrandKit) -> anyhow::Result<PathBuf> {
    if !valid_name(name) {
        anyhow::bail!("brand kit names are 1-40 letters, digits, - or _ (got {name:?})");
    }
    let path = dir.join(format!("{name}.json"));
    std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(&path, serde_json::to_string_pretty(kit)?))
        .map_err(|e| anyhow::anyhow!("saving brand kit {}: {e}", path.display()))?;
    Ok(path)
}

/// Every kit in `dir`, by name. Unreadable files are listed with the error
/// as their description.
pub fn list_in(dir: &Path) -> Vec<KitInfo> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut v: Vec<KitInfo> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| {
            let name = p.file_stem()?.to_string_lossy().into_owned();
            let description = match std::fs::read_to_string(&p)
                .map_err(anyhow::Error::from)
                .and_then(|t| BrandKit::from_json(&t).map_err(anyhow::Error::from))
            {
                Ok(k) => k.description,
                Err(e) => Some(format!("unreadable: {e}")),
            };
            Some(KitInfo {
                name,
                description,
                path: p.to_string_lossy().into_owned(),
            })
        })
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

/// Loads a kit by saved name (in `dir`) or by path to a JSON file.
pub fn load_in(dir: &Path, name_or_path: &str) -> anyhow::Result<BrandKit> {
    let p = Path::new(name_or_path);
    let path = if valid_name(name_or_path) && !p.is_file() {
        dir.join(format!("{name_or_path}.json"))
    } else {
        p.to_path_buf()
    };
    let text = std::fs::read_to_string(&path).map_err(|e| {
        let names: Vec<String> = list_in(dir).into_iter().map(|k| k.name).collect();
        anyhow::anyhow!(
            "no brand kit {name_or_path:?} ({e}); saved kits: {}",
            if names.is_empty() {
                "none yet".to_owned()
            } else {
                names.join(", ")
            }
        )
    })?;
    BrandKit::from_json(&text).map_err(|e| anyhow::anyhow!("reading {}: {e}", path.display()))
}

/// [`save_in`] the default folder.
pub fn save(name: &str, kit: &BrandKit) -> anyhow::Result<PathBuf> {
    save_in(&brand_dir(), name, kit)
}

/// [`list_in`] the default folder.
pub fn list() -> Vec<KitInfo> {
    list_in(&brand_dir())
}

/// [`load_in`] the default folder.
pub fn load(name_or_path: &str) -> anyhow::Result<BrandKit> {
    load_in(&brand_dir(), name_or_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_list_load() {
        let d = tempfile::tempdir().unwrap();
        let kit = BrandKit::from_json(r#"{"description":"Acme","output":{"grade":"MobilePop"}}"#)
            .unwrap();
        let p = save_in(d.path(), "acme", &kit).unwrap();
        assert!(save_in(d.path(), "../evil", &kit).is_err());
        std::fs::write(d.path().join("broken.json"), "{").unwrap();
        let l = list_in(d.path());
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].name, "acme");
        assert_eq!(l[0].description.as_deref(), Some("Acme"));
        assert!(
            l[1].description
                .as_deref()
                .unwrap()
                .starts_with("unreadable")
        );
        assert_eq!(load_in(d.path(), "acme").unwrap(), kit);
        assert_eq!(load_in(d.path(), &p.to_string_lossy()).unwrap(), kit);
        let e = load_in(d.path(), "nope").unwrap_err().to_string();
        assert!(e.contains("saved kits: acme, broken"), "{e}");
    }

    #[test]
    fn a_malformed_kit_names_its_file() {
        let d = tempfile::tempdir().unwrap();
        let broken = d.path().join("broken.json");
        std::fs::write(&broken, "{").unwrap();
        for by in ["broken", &*broken.to_string_lossy()] {
            let e = load_in(d.path(), by).unwrap_err().to_string();
            assert!(e.contains(&broken.display().to_string()), "{e}");
            assert!(e.contains("brand kit"), "{e}");
        }
    }

    #[test]
    fn a_failed_save_names_its_file() {
        let d = tempfile::tempdir().unwrap();
        // A file where the folder should be: the folder cannot be created.
        let blocked = d.path().join("blocked");
        std::fs::write(&blocked, "").unwrap();
        let kit = BrandKit::from_json("{}").unwrap();
        let e = save_in(&blocked, "acme", &kit).unwrap_err().to_string();
        assert!(e.contains("saving brand kit"), "{e}");
        assert!(
            e.contains(&blocked.join("acme.json").display().to_string()),
            "{e}"
        );
    }
}
