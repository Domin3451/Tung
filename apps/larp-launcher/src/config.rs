//! Launcher configuration persistence, default/portable mode detection,
//! and optional DLSS (Streamline) / FSR folder resolution.
//!
//! Copyright (C) 2026 Larp contributors (GPL-3.0-or-later).
//! Configuration and guided setup layout inspired by Foxhound
//! (`readmet3xt-lab/foxhound`, GPL-3.0-or-later).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConsoleSelection {
    #[default]
    Auto,
    SeriesX,
    SeriesS,
}

impl ConsoleSelection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::SeriesX => "series-x",
            Self::SeriesS => "series-s",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "series-x" | "seriesx" | "x" => Self::SeriesX,
            "series-s" | "seriess" | "s" => Self::SeriesS,
            _ => Self::Auto,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BudgetSelection {
    #[default]
    Auto,
    Default,
    Mb(u64),
}

impl BudgetSelection {
    pub fn as_str(self) -> String {
        match self {
            Self::Auto => "auto".to_owned(),
            Self::Default => "default".to_owned(),
            Self::Mb(mb) => mb.to_string(),
        }
    }

    pub fn parse(s: &str) -> Self {
        let trimmed = s.trim();
        if trimmed.eq_ignore_ascii_case("default") {
            Self::Default
        } else if let Ok(mb) = trimmed.parse::<u64>() {
            Self::Mb(mb)
        } else {
            Self::Auto
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeMode {
    #[default]
    System,
    Dark,
    Light,
}

impl ThemeMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "dark" | "night" => Self::Dark,
            "light" | "day" => Self::Light,
            _ => Self::System,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LauncherConfig {
    /// Selected UI language tag (`"auto"` follows OS UI language).
    pub language: String,
    pub theme: ThemeMode,
    pub game_dir: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub cache_dir: Option<PathBuf>,
    pub dlss_dir: Option<PathBuf>,
    pub fsr_dir: Option<PathBuf>,
    pub console_mode: ConsoleSelection,
    pub stream_budget: BudgetSelection,
    pub pipeline_wait_ms: u64,
    pub skip_intro: bool,
    pub close_on_launch: bool,
}

impl Default for LauncherConfig {
    fn default() -> Self {
        Self {
            language: "auto".to_owned(),
            theme: ThemeMode::System,
            game_dir: None,
            data_dir: None,
            cache_dir: None,
            dlss_dir: None,
            fsr_dir: None,
            console_mode: ConsoleSelection::Auto,
            stream_budget: BudgetSelection::Auto,
            pipeline_wait_ms: 0,
            skip_intro: false,
            close_on_launch: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigLocation {
    pub path: PathBuf,
    pub portable: bool,
}

impl LauncherConfig {
    /// Returns `<exe_dir>\launcher.ini` if it already exists (portable mode),
    /// otherwise `%LOCALAPPDATA%\larp\launcher.ini` so upgrading into a new
    /// release folder preserves user settings.
    pub fn locate(exe_dir: &Path) -> ConfigLocation {
        let portable_path = exe_dir.join("launcher.ini");
        if portable_path.is_file() {
            return ConfigLocation { path: portable_path, portable: true };
        }
        let standard = default_app_root()
            .map(|r| r.join("launcher.ini"))
            .unwrap_or_else(|| portable_path.clone());
        ConfigLocation { path: standard, portable: false }
    }

    pub fn load_or_default(location: &ConfigLocation) -> Self {
        let ini_text = std::fs::read_to_string(&location.path).ok();
        let mut cfg = match ini_text.as_deref() {
            Some(text) => Self::from_ini(text),
            None => Self::default(),
        };
        let has_ini_key = |key: &str| -> bool {
            ini_text.as_deref().is_some_and(|text| {
                text.lines().any(|line| {
                    let t = line.trim();
                    !t.is_empty()
                        && !t.starts_with([';', '#', '['])
                        && t.split_once('=')
                            .is_some_and(|(k, _)| k.trim() == key)
                })
            })
        };
        if !has_ini_key("pipeline_wait_ms")
            && let Some(ms) = std::env::var("LARP_PIPELINE_WAIT_MS")
                .ok()
                .and_then(|v| v.trim().parse::<u64>().ok())
        {
            cfg.pipeline_wait_ms = ms;
        }
        if !has_ini_key("skip_intro")
            && std::env::var("LARP_SKIP_INTRO").is_ok_and(|v| v.trim() == "1")
        {
            cfg.skip_intro = true;
        }
        if cfg.game_dir.is_none() {
            cfg.game_dir = non_empty_env_path("LARP_GAME_DIR");
        }
        if cfg.data_dir.is_none() {
            cfg.data_dir = non_empty_env_path("LARP_DATA_DIR");
        }
        if cfg.cache_dir.is_none() {
            cfg.cache_dir = non_empty_env_path("LARP_CACHE_DIR");
        }
        if cfg.dlss_dir.is_none() {
            cfg.dlss_dir = non_empty_env_path("LARP_DLSS_PATH");
        }
        if cfg.fsr_dir.is_none() {
            cfg.fsr_dir = non_empty_env_path("LARP_FSR_PATH");
        }
        cfg
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        std::fs::write(path, self.to_ini())
            .with_context(|| format!("writing {}", path.display()))
    }

    pub fn effective_data_dir(&self) -> Option<PathBuf> {
        self.data_dir
            .clone()
            .or_else(|| default_app_root().map(|r| r.join("data")))
    }

    pub fn effective_cache_dir(&self) -> Option<PathBuf> {
        self.cache_dir
            .clone()
            .or_else(|| default_app_root().map(|r| r.join("cache")))
    }

    pub fn from_ini(text: &str) -> Self {
        let mut cfg = Self::default();
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with([';', '#', '[']) {
                continue;
            }
            let Some((key, value)) = trimmed.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let value = value.trim();
            match key {
                "language" if !value.is_empty() => cfg.language = value.to_owned(),
                "theme" => cfg.theme = ThemeMode::parse(value),
                "game_dir" => cfg.game_dir = non_empty_path(value),
                "data_dir" => cfg.data_dir = non_empty_path(value),
                "cache_dir" => cfg.cache_dir = non_empty_path(value),
                "dlss_dir" => cfg.dlss_dir = non_empty_path(value),
                "fsr_dir" => cfg.fsr_dir = non_empty_path(value),
                "console_mode" => cfg.console_mode = ConsoleSelection::parse(value),
                "stream_budget" => cfg.stream_budget = BudgetSelection::parse(value),
                "pipeline_wait_ms" => cfg.pipeline_wait_ms = value.parse::<u64>().unwrap_or(0),
                "skip_intro" => {
                    cfg.skip_intro = matches!(value.to_ascii_lowercase().as_str(), "1" | "true" | "yes")
                }
                "close_on_launch" => {
                    cfg.close_on_launch = matches!(value.to_ascii_lowercase().as_str(), "1" | "true" | "yes")
                }
                _ => {}
            }
        }
        cfg
    }

    pub fn to_ini(&self) -> String {
        let fmt_path = |p: &Option<PathBuf>| -> String {
            p.as_ref().map(|v| v.display().to_string()).unwrap_or_default()
        };
        format!(
            "; Larp Launcher configuration\n\
             [launcher]\n\
             language = {}\n\
             theme = {}\n\
             game_dir = {}\n\
             data_dir = {}\n\
             cache_dir = {}\n\
             dlss_dir = {}\n\
             fsr_dir = {}\n\
             console_mode = {}\n\
             stream_budget = {}\n\
             pipeline_wait_ms = {}\n\
             skip_intro = {}\n\
             close_on_launch = {}\n",
            self.language,
            self.theme.as_str(),
            fmt_path(&self.game_dir),
            fmt_path(&self.data_dir),
            fmt_path(&self.cache_dir),
            fmt_path(&self.dlss_dir),
            fmt_path(&self.fsr_dir),
            self.console_mode.as_str(),
            self.stream_budget.as_str(),
            self.pipeline_wait_ms,
            if self.skip_intro { "true" } else { "false" },
            if self.close_on_launch { "true" } else { "false" },
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OptionalSdkStatus {
    Unconfigured,
    AutoDetected(PathBuf),
    Ready(PathBuf),
    Invalid,
}

impl OptionalSdkStatus {
    pub fn resolved_path(&self) -> Option<&Path> {
        match self {
            Self::AutoDetected(p) | Self::Ready(p) => Some(p.as_path()),
            Self::Unconfigured | Self::Invalid => None,
        }
    }
}

/// Resolves the folder containing `nvngx_dlss.dll`.
/// When the user picks a Streamline SDK root folder, `bin\x64` is checked automatically.
pub fn resolve_dlss_dir(configured: Option<&Path>, runtime_dir: Option<&Path>) -> OptionalSdkStatus {
    const DLL: &str = "nvngx_dlss.dll";
    if let Some(dir) = configured {
        return find_dll_folder(dir, &[".", r"bin\x64"], DLL)
            .map(OptionalSdkStatus::Ready)
            .unwrap_or(OptionalSdkStatus::Invalid);
    }
    if let Some(rt) = runtime_dir {
        for sub in ["dlss", "streamline", r"streamline\bin\x64"] {
            if let Some(found) = find_dll_folder(&rt.join(sub), &[".", r"bin\x64"], DLL) {
                return OptionalSdkStatus::AutoDetected(found);
            }
        }
    }
    OptionalSdkStatus::Unconfigured
}

/// Resolves the folder containing `amd_fidelityfx_loader_dx12.dll`.
pub fn resolve_fsr_dir(configured: Option<&Path>, runtime_dir: Option<&Path>) -> OptionalSdkStatus {
    const DLL: &str = "amd_fidelityfx_loader_dx12.dll";
    if let Some(dir) = configured {
        return find_dll_folder(dir, &[".", r"bin\x64", "bin"], DLL)
            .map(OptionalSdkStatus::Ready)
            .unwrap_or(OptionalSdkStatus::Invalid);
    }
    if let Some(rt) = runtime_dir {
        for sub in ["fsr", "fidelityfx"] {
            if let Some(found) = find_dll_folder(&rt.join(sub), &[".", r"bin\x64", "bin"], DLL) {
                return OptionalSdkStatus::AutoDetected(found);
            }
        }
    }
    OptionalSdkStatus::Unconfigured
}

fn find_dll_folder(base: &Path, subdirs: &[&str], dll: &str) -> Option<PathBuf> {
    for sub in subdirs {
        let candidate = if *sub == "." { base.to_path_buf() } else { base.join(sub) };
        if candidate.join(dll).is_file() {
            return Some(candidate);
        }
    }
    None
}

pub fn default_app_root() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("XDG_CACHE_HOME"))
        .map(|base| PathBuf::from(base).join("larp"))
}

fn non_empty_path(s: &str) -> Option<PathBuf> {
    let t = s.trim();
    (!t.is_empty()).then(|| PathBuf::from(t))
}

fn non_empty_env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("larp_launcher_test_{name}_{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn ini_roundtrip_preserves_all_fields() {
        let cfg = LauncherConfig {
            language: "zh-CN".to_owned(),
            theme: ThemeMode::Light,
            game_dir: Some(PathBuf::from(r"D:\Titles\SampleGDK")),
            data_dir: Some(PathBuf::from(r"D:\Saves")),
            cache_dir: Some(PathBuf::from(r"D:\Cache")),
            dlss_dir: Some(PathBuf::from(r"D:\SDK\Streamline")),
            fsr_dir: None,
            console_mode: ConsoleSelection::SeriesS,
            stream_budget: BudgetSelection::Mb(2500),
            pipeline_wait_ms: 8,
            skip_intro: true,
            close_on_launch: true,
        };
        let ini = cfg.to_ini();
        let parsed = LauncherConfig::from_ini(&ini);
        assert_eq!(parsed, cfg);
    }

    #[test]
    fn locate_switches_to_portable_when_ini_exists_beside_exe() {
        let dir = temp_dir("portable");
        assert!(!LauncherConfig::locate(&dir).portable);
        let ini = dir.join("launcher.ini");
        std::fs::write(&ini, "[launcher]\nlanguage = en\n").unwrap();
        let loc = LauncherConfig::locate(&dir);
        assert!(loc.portable);
        assert_eq!(loc.path, ini);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dlss_resolver_finds_streamline_bin_x64() {
        let dir = temp_dir("streamline");
        let bin = dir.join("bin").join("x64");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("nvngx_dlss.dll"), b"MZ").unwrap();

        assert_eq!(resolve_dlss_dir(Some(&dir), None), OptionalSdkStatus::Ready(bin));

        let invalid = temp_dir("invalid_dlss");
        assert_eq!(resolve_dlss_dir(Some(&invalid), None), OptionalSdkStatus::Invalid);

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&invalid);
    }

    #[test]
    fn fsr_resolver_auto_detects_runtime_fsr_dir() {
        let dir = temp_dir("fsr");
        let fsr = dir.join("fsr");
        std::fs::create_dir_all(&fsr).unwrap();
        std::fs::write(fsr.join("amd_fidelityfx_loader_dx12.dll"), b"MZ").unwrap();

        assert_eq!(resolve_fsr_dir(None, Some(&dir)), OptionalSdkStatus::AutoDetected(fsr));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn theme_mode_parse_handles_variants_and_fallback() {
        assert_eq!(ThemeMode::parse("system"), ThemeMode::System);
        assert_eq!(ThemeMode::parse("auto"), ThemeMode::System);
        assert_eq!(ThemeMode::parse("dark"), ThemeMode::Dark);
        assert_eq!(ThemeMode::parse("LIGHT"), ThemeMode::Light);
        assert_eq!(ThemeMode::parse("unknown"), ThemeMode::System);
    }
}
