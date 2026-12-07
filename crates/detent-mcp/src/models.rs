//! Zero-setup speech recognition: find or download the default whisper.cpp
//! model on first use, so `index_media` gets word timings without the user
//! configuring anything.
//!
//! * The model goes to the platform cache folder (`DETENT_MODEL_DIR` to
//!   override): `~/.cache/detent/models` on Linux,
//!   `~/Library/Caches/detent/models` on macOS, `%LOCALAPPDATA%\detent\models`
//!   on Windows.
//! * It is fetched over HTTPS with `curl` (shipped with Linux, macOS and
//!   Windows 10+), into a `.part` file that is renamed only after it checks
//!   out: the GGML magic number and a plausible size.
//! * Nothing is downloaded unless a whisper backend can use it (detent built
//!   with `--features whisper`, or `whisper-cli` found), or when
//!   `DETENT_AUTO_MODEL=0`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Where models are downloaded from (`DETENT_MODEL_URL_BASE` to use a mirror).
pub const MODEL_URL_BASE: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main";

/// GGML file magic (`0x67676d6c`, "ggml"), as stored little-endian.
const GGML_MAGIC: [u8; 4] = [0x6c, 0x6d, 0x67, 0x67];

/// Smaller files are truncated downloads or error pages (the smallest
/// useful model, tiny, is about 75 MB).
const MIN_MODEL_BYTES: u64 = 30_000_000;

/// Which whisper model to download. Bigger is more accurate and slower.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum ModelSize {
    /// ~75 MB; fastest, rough on names and accents.
    Tiny,
    /// ~145 MB; the default: about 10x realtime on a laptop CPU.
    #[default]
    Base,
    /// ~470 MB; clearly better on accents, music and crosstalk; ~3x slower.
    Small,
    /// ~1.5 GB; near the best, slow on CPU.
    Medium,
    /// ~550 MB (large-v3-turbo, 5-bit): near large-v3 accuracy, multilingual
    /// only; slower than small, much faster than medium.
    LargeTurbo,
}

impl ModelSize {
    /// Every size, smallest first.
    pub const ALL: [Self; 5] = [
        Self::Tiny,
        Self::Base,
        Self::Small,
        Self::Medium,
        Self::LargeTurbo,
    ];

    /// The name used in JSON and on the command line.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tiny => "tiny",
            Self::Base => "base",
            Self::Small => "small",
            Self::Medium => "medium",
            Self::LargeTurbo => "large-turbo",
        }
    }

    /// Rough download size, for the log line.
    pub fn approx_mb(self) -> u32 {
        match self {
            Self::Tiny => 75,
            Self::Base => 145,
            Self::Small => 470,
            Self::Medium => 1_500,
            Self::LargeTurbo => 550,
        }
    }

    /// The ggml file: English-only `.en` models when the language is English
    /// (they are more accurate on English at the same size), multilingual
    /// otherwise.
    pub fn file_name(self, language: Option<&str>) -> &'static str {
        let en = language.is_some_and(|l| l.eq_ignore_ascii_case("en"));
        match (self, en) {
            (Self::Tiny, true) => "ggml-tiny.en.bin",
            (Self::Tiny, false) => "ggml-tiny.bin",
            (Self::Base, true) => "ggml-base.en.bin",
            (Self::Base, false) => "ggml-base.bin",
            (Self::Small, true) => "ggml-small.en.bin",
            (Self::Small, false) => "ggml-small.bin",
            (Self::Medium, true) => "ggml-medium.en.bin",
            (Self::Medium, false) => "ggml-medium.bin",
            (Self::LargeTurbo, _) => "ggml-large-v3-turbo-q5_0.bin",
        }
    }

    /// From `DETENT_WHISPER_SIZE`, else `base`.
    pub fn from_env() -> Self {
        std::env::var("DETENT_WHISPER_SIZE")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or_default()
    }
}

impl std::str::FromStr for ModelSize {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let s = s.trim().to_ascii_lowercase();
        let s = match s.as_str() {
            "large" | "large-v3-turbo" | "turbo" => "large-turbo",
            other => other,
        };
        Self::ALL
            .into_iter()
            .find(|m| m.as_str() == s)
            .ok_or_else(|| {
                let names: Vec<_> = Self::ALL.iter().map(|m| m.as_str()).collect();
                format!("unknown model size {s:?}; use one of {}", names.join(", "))
            })
    }
}

/// The model used when none is configured: `base`, English-only when the
/// language is English.
pub fn default_model_name(language: Option<&str>) -> &'static str {
    ModelSize::Base.file_name(language)
}

/// The folder models are cached in.
pub fn model_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("DETENT_MODEL_DIR") {
        return PathBuf::from(d);
    }
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        home().map(|h| h.join("Library").join("Caches"))
    } else {
        std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| home().map(|h| h.join(".cache")))
    };
    base.unwrap_or_else(std::env::temp_dir)
        .join("detent")
        .join("models")
}

/// Whether automatic downloads are allowed (`DETENT_AUTO_MODEL=0` turns
/// them off).
pub fn auto_download_enabled() -> bool {
    !std::env::var("DETENT_AUTO_MODEL")
        .is_ok_and(|v| matches!(v.trim(), "0" | "false" | "off" | "no"))
}

/// Finds an executable on `PATH` (with `.exe` on Windows).
pub fn find_on_path(name: &str) -> Option<PathBuf> {
    let p = Path::new(name);
    if p.components().count() > 1 {
        return p.is_file().then(|| p.to_path_buf());
    }
    let exts: &[&str] = if cfg!(windows) { &["exe", ""] } else { &[""] };
    std::env::split_paths(&std::env::var_os("PATH")?)
        .flat_map(|dir| {
            exts.iter().map(move |e| {
                let f = dir.join(name);
                if e.is_empty() { f } else { f.with_extension(e) }
            })
        })
        .find(|f| f.is_file())
}

/// Whether this build can transcribe once it has a model.
pub fn asr_backend_available(whisper_cli: Option<&Path>) -> bool {
    if cfg!(feature = "whisper") {
        return true;
    }
    let cli = whisper_cli
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os("DETENT_WHISPER_CLI").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("whisper-cli"));
    find_on_path(&cli.to_string_lossy()).is_some()
}

/// Whether `path` looks like a complete GGML model.
pub fn looks_like_ggml(path: &Path) -> bool {
    use std::io::Read as _;
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    let mut magic = [0_u8; 4];
    meta.len() >= MIN_MODEL_BYTES
        && std::fs::File::open(path)
            .and_then(|mut f| f.read_exact(&mut magic))
            .is_ok()
        && magic == GGML_MAGIC
}

/// Where models are cached and fetched from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelStore {
    /// Cache folder.
    pub dir: PathBuf,
    /// URL prefix; the model file name is appended.
    pub url_base: String,
}

impl ModelStore {
    /// From `DETENT_MODEL_DIR` / `DETENT_MODEL_URL_BASE`, else the defaults.
    pub fn from_env() -> Self {
        Self {
            dir: model_dir(),
            url_base: std::env::var("DETENT_MODEL_URL_BASE")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| MODEL_URL_BASE.into()),
        }
    }

    /// Returns the cached model `name`, downloading it first if needed.
    /// `log` receives one line before a download starts.
    pub fn ensure(&self, name: &str, log: &mut dyn FnMut(&str)) -> anyhow::Result<PathBuf> {
        let path = self.dir.join(name);
        if looks_like_ggml(&path) {
            return Ok(path);
        }
        std::fs::create_dir_all(&self.dir)?;
        let url = format!("{}/{name}", self.url_base.trim_end_matches('/'));
        let part = self.dir.join(format!("{name}.part"));
        let mb = ModelSize::ALL
            .into_iter()
            .find(|m| m.file_name(Some("en")) == name || m.file_name(None) == name)
            .map_or_else(String::new, |m| format!(" (~{} MB, once)", m.approx_mb()));
        log(&format!(
            "downloading the speech model {name}{mb} to {}",
            self.dir.display()
        ));
        let status = Command::new("curl")
            .args(["-fsSL", "--retry", "3", "--connect-timeout", "20", "-o"])
            .arg(&part)
            .arg(&url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .status();
        let manual = || {
            format!(
                "download {url} yourself and set DETENT_WHISPER_MODEL to its path (or pass a \
                 transcript), or set DETENT_AUTO_MODEL=0 to index without speech recognition"
            )
        };
        match status {
            Ok(s) if s.success() => {}
            Ok(s) => {
                let _ = std::fs::remove_file(&part);
                anyhow::bail!(
                    "downloading the speech model failed (curl {s}); {}",
                    manual()
                );
            }
            Err(e) => anyhow::bail!(
                "could not run curl to fetch the speech model ({e}); {}",
                manual()
            ),
        }
        if !looks_like_ggml(&part) {
            let _ = std::fs::remove_file(&part);
            anyhow::bail!(
                "the downloaded file is not a whisper model (wrong magic or too small); {}",
                manual()
            );
        }
        std::fs::rename(&part, &path)?;
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_model(path: &Path, magic: [u8; 4], len: u64) {
        use std::io::Write as _;
        let mut f = std::fs::File::create(path).unwrap();
        f.write_all(&magic).unwrap();
        f.set_len(len).unwrap();
    }

    /// `file:///C:/x` on Windows, `file:///x` elsewhere.
    fn file_url(p: &Path) -> String {
        let p = p.display().to_string().replace('\\', "/");
        format!("file://{}{p}", if p.starts_with('/') { "" } else { "/" })
    }

    #[test]
    fn model_names_follow_the_language() {
        assert_eq!(default_model_name(Some("en")), "ggml-base.en.bin");
        assert_eq!(default_model_name(Some("EN")), "ggml-base.en.bin");
        assert_eq!(default_model_name(Some("fr")), "ggml-base.bin");
        assert_eq!(default_model_name(None), "ggml-base.bin");
    }

    #[test]
    fn sizes_parse_and_map_to_files() {
        assert_eq!("small".parse::<ModelSize>(), Ok(ModelSize::Small));
        assert_eq!("Turbo".parse::<ModelSize>(), Ok(ModelSize::LargeTurbo));
        assert!(
            "huge"
                .parse::<ModelSize>()
                .unwrap_err()
                .contains("large-turbo")
        );
        assert_eq!(ModelSize::Small.file_name(Some("en")), "ggml-small.en.bin");
        assert_eq!(ModelSize::Medium.file_name(Some("de")), "ggml-medium.bin");
        assert_eq!(
            ModelSize::LargeTurbo.file_name(Some("en")),
            "ggml-large-v3-turbo-q5_0.bin"
        );
        let j: ModelSize = serde_json::from_str("\"large-turbo\"").unwrap();
        assert_eq!(j, ModelSize::LargeTurbo);
        for m in ModelSize::ALL {
            assert_eq!(m.as_str().parse::<ModelSize>(), Ok(m));
        }
    }

    #[test]
    fn ggml_check_rejects_error_pages_and_truncation() {
        let d = tempfile::tempdir().unwrap();
        let good = d.path().join("good.bin");
        fake_model(&good, GGML_MAGIC, MIN_MODEL_BYTES);
        assert!(looks_like_ggml(&good));
        let html = d.path().join("html.bin");
        fake_model(&html, *b"<htm", MIN_MODEL_BYTES);
        assert!(!looks_like_ggml(&html));
        let short = d.path().join("short.bin");
        fake_model(&short, GGML_MAGIC, 1_000);
        assert!(!looks_like_ggml(&short));
        assert!(!looks_like_ggml(&d.path().join("missing.bin")));
    }

    #[test]
    fn ensure_downloads_once_and_rejects_bad_files() {
        if find_on_path("curl").is_none() {
            eprintln!("skipping: curl not found");
            return;
        }
        let mirror = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        fake_model(
            &mirror.path().join("ggml-base.bin"),
            GGML_MAGIC,
            MIN_MODEL_BYTES,
        );
        fake_model(&mirror.path().join("bad.bin"), *b"<htm", MIN_MODEL_BYTES);
        let store = ModelStore {
            dir: cache.path().join("models"),
            url_base: file_url(mirror.path()),
        };
        let mut logs = Vec::new();
        let p = store
            .ensure("ggml-base.bin", &mut |l| logs.push(l.to_owned()))
            .unwrap();
        assert_eq!(p, store.dir.join("ggml-base.bin"));
        assert!(looks_like_ggml(&p));
        assert_eq!(logs.len(), 1);
        // Cached: no second download.
        store
            .ensure("ggml-base.bin", &mut |l| logs.push(l.to_owned()))
            .unwrap();
        assert_eq!(logs.len(), 1);
        // Not a model: refused, nothing left behind.
        let err = store
            .ensure("bad.bin", &mut |_| {})
            .unwrap_err()
            .to_string();
        assert!(err.contains("not a whisper model"), "{err}");
        assert!(!store.dir.join("bad.bin").exists());
        assert!(!store.dir.join("bad.bin.part").exists());
        // Missing on the server: a clear error with the manual fix.
        let err = store
            .ensure("nope.bin", &mut |_| {})
            .unwrap_err()
            .to_string();
        assert!(err.contains("DETENT_WHISPER_MODEL"), "{err}");
    }

    #[test]
    fn path_lookup() {
        assert!(find_on_path("definitely-not-a-real-binary-xyz").is_none());
        if cfg!(unix) {
            assert!(find_on_path("sh").is_some());
        }
    }
}
