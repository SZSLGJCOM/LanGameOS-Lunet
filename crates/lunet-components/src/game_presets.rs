//! Bounded game engine fingerprinting and GPU-tier smart configuration suggestions.
//!
//! Pure heuristics operating only on a bounded portion of a local installation's layout and
//! open Steam AppID metadata; zero remote calls and never touches `VERIFIED_ADRENO_*`.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::game_config::{
    CpuAffinityMode, DisplayMode, GameConfig, GpuSpoofProfile, PerfProfile, PresentUpscaleMode,
    TranslatorChoice, TranslatorPreset, WineSyncMode,
};
use crate::tier::GpuTier;

/// Detected Windows game engine / runtime family.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DetectedEngine {
    Unity,
    Unreal5,
    Unreal4Or5,
    Godot,
    VisualNovel,
    RpgMaker,
    Indie2D,
    Source,
    Dx9Legacy,
    #[default]
    Unknown,
}

impl DetectedEngine {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Unity => "Unity",
            Self::Unreal5 => "Unreal Engine 5",
            Self::Unreal4Or5 => "Unreal Engine 4/5",
            Self::Godot => "Godot",
            Self::VisualNovel => "文字冒险 / Visual Novel",
            Self::RpgMaker => "RPG Maker / NW.js",
            Self::Indie2D => "独立 2D 游戏",
            Self::Source => "Source Engine",
            Self::Dx9Legacy => "DirectX 9 传统引擎",
            Self::Unknown => "通用 Windows 游戏",
        }
    }
}

/// Complete smart recommendation returned by [`suggest_config`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GamePresetSuggestion {
    pub engine: DetectedEngine,
    pub matched_app_id: Option<String>,
    pub summary: String,
    pub reasons: Vec<String>,
    pub config: GameConfig,
}

const MAX_SCAN_ENTRIES: usize = 128;
const MAX_TOTAL_ENTRIES: usize = 2048;

#[derive(Default)]
struct EngineMarkers {
    unity: bool,
    unreal5: bool,
    unreal: bool,
    d3d12_agility: bool,
    godot: bool,
    visual_novel: bool,
    rpg_maker: bool,
    indie_2d: bool,
    source: bool,
    dx9: bool,
}

fn scan_dir_bounded(dir: &Path, depth: u8, remaining: &mut usize, out: &mut EngineMarkers) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for entry in rd.take(MAX_SCAN_ENTRIES).flatten() {
        if *remaining == 0 {
            break;
        }
        *remaining -= 1;
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let lower = name.to_ascii_lowercase();
        if ft.is_dir() {
            if lower == "renpy" {
                out.visual_novel = true;
            }
            if lower.ends_with("_data") {
                let p = entry.path();
                if p.join("globalgamemanagers").is_file()
                    || p.join("resources.assets").is_file()
                    || p.join("level0").is_file()
                {
                    out.unity = true;
                }
            }
            if lower == "engine" && entry.path().join("Binaries/Win64").is_dir() {
                out.unreal = true;
            }
            if lower == "d3d12"
                && (entry.path().join("D3D12Core.dll").is_file()
                    || entry.path().join("d3d12core.dll").is_file())
            {
                out.d3d12_agility = true;
            }
            if lower == "www" && entry.path().join("js/rpg_core.js").is_file() {
                out.rpg_maker = true;
            }
            if lower == "js" && entry.path().join("rmmz_core.js").is_file() {
                out.rpg_maker = true;
            }
            if depth < 4
                && !matches!(
                    lower.as_str(),
                    "saves"
                        | "save"
                        | "saved"
                        | "logs"
                        | "cache"
                        | "mono"
                        | "monobleedingedge"
                        | "il2cpp_data"
                        | "movies"
                        | "audio"
                        | "localization"
                        | "intermediate"
                )
            {
                scan_dir_bounded(&entry.path(), depth + 1, remaining, out);
            }
        } else if ft.is_file() {
            if lower == "unityplayer.dll" {
                out.unity = true;
            } else if lower == "d3d12core.dll" {
                out.d3d12_agility = true;
            } else if lower == "ueprereqsetup_x64.exe"
                || lower.ends_with(".utoc")
                || lower.ends_with(".ucas")
            {
                out.unreal5 = true;
            } else if lower == "ue4prereqsetup_x64.exe"
                || lower.ends_with(".pak") && lower.contains("_windowsnoeditor")
                || lower.ends_with("-windows.pak")
            {
                out.unreal = true;
            } else if lower.ends_with(".pck") || (lower.starts_with("godot") && lower.ends_with(".exe")) {
                out.godot = true;
            } else if lower.ends_with(".rpa")
                || lower.ends_with(".xp3")
                || lower.ends_with(".pfs")
                || lower.ends_with(".moc3")
                || (lower.starts_with("krkr") && lower.ends_with(".exe"))
                || matches!(
                    lower.as_str(),
                    "bgi.exe" | "siglusengine.exe" | "advhd.exe" | "tyrano.exe"
                )
            {
                out.visual_novel = true;
            } else if matches!(lower.as_str(), "game.rgss3a" | "game.rgss2a" | "game.rgssad")
                || (lower == "nw.exe" && dir.join("www").is_dir())
            {
                out.rpg_maker = true;
            } else if matches!(
                lower.as_str(),
                "love.dll" | "data.win" | "fna.dll" | "monogame.framework.dll"
            ) || lower.ends_with(".love")
            {
                out.indie_2d = true;
            } else if lower == "tier0.dll" || lower == "vstdlib.dll" {
                out.source = true;
            } else if lower == "d3d9.dll" || lower.starts_with("d3dx9_") && lower.ends_with(".dll") {
                out.dx9 = true;
            }
        }
    }
}

/// Detect the primary game engine from an install directory using a bounded scan.
pub fn detect_engine(install_dir: &Path) -> DetectedEngine {
    if !install_dir.is_dir() {
        return DetectedEngine::Unknown;
    }
    let mut m = EngineMarkers::default();
    let mut remaining = MAX_TOTAL_ENTRIES;
    scan_dir_bounded(install_dir, 0, &mut remaining, &mut m);
    if m.unreal5 || (m.unreal && m.d3d12_agility && !m.unity) {
        DetectedEngine::Unreal5
    } else if m.unreal {
        DetectedEngine::Unreal4Or5
    } else if m.unity {
        DetectedEngine::Unity
    } else if m.godot {
        DetectedEngine::Godot
    } else if m.visual_novel {
        DetectedEngine::VisualNovel
    } else if m.rpg_maker {
        DetectedEngine::RpgMaker
    } else if m.indie_2d {
        DetectedEngine::Indie2D
    } else if m.source {
        DetectedEngine::Source
    } else if m.dx9 {
        DetectedEngine::Dx9Legacy
    } else {
        DetectedEngine::Unknown
    }
}

fn configure_heavy_game(cfg: &mut GameConfig) {
    cfg.translator = TranslatorChoice::Auto;
    cfg.fps_limit = Some(30);
    cfg.resolution = Some("1280x720".to_owned());
    cfg.render_scale = Some(75);
    cfg.upscale_mode = PresentUpscaleMode::Fsr1;
    cfg.perf_profile = PerfProfile::Performance;
    cfg.cpu_affinity = CpuAffinityMode::PerformanceCores;
    cfg.dxvk_async = Some(true);
    cfg.gpu_spoof = GpuSpoofProfile::NvidiaRtx3060;
}

fn configure_unreal5(cfg: &mut GameConfig) {
    configure_heavy_game(cfg);
    cfg.preset = TranslatorPreset::Default;
    cfg.vkd3d = true;
    cfg.env.insert("VKD3D_FEATURE_LEVEL".to_owned(), "12_1".to_owned());
}

fn apply_app_preset(app_id: &str, cfg: &mut GameConfig) -> Option<(DetectedEngine, &'static str)> {
    match app_id {
        // Balatro: Love2D / lightweight 60fps
        "2379780" => {
            cfg.fps_limit = Some(60);
            cfg.preset = TranslatorPreset::Default;
            cfg.perf_profile = PerfProfile::Battery;
            cfg.upscale_mode = PresentUpscaleMode::Cas;
            Some((DetectedEngine::Unknown, "Balatro 2D 卡牌已预设 60 FPS 节能稳帧与 CAS 文本锐化"))
        }
        // Stardew Valley: XNA/MonoGame lightweight
        "413150" => {
            cfg.fps_limit = Some(60);
            cfg.preset = TranslatorPreset::Stable;
            cfg.perf_profile = PerfProfile::Balanced;
            cfg.upscale_mode = PresentUpscaleMode::Cas;
            Some((DetectedEngine::Dx9Legacy, "星露谷物语预设 60 FPS 稳帧与像素 CAS 清晰锐化"))
        }
        // Hades: custom/3D isometric, benefits from Fsync + performance cores
        "1145360" => {
            cfg.fps_limit = Some(60);
            cfg.preset = TranslatorPreset::Performance;
            cfg.perf_profile = PerfProfile::Performance;
            cfg.cpu_affinity = CpuAffinityMode::PerformanceCores;
            cfg.resolution = Some("1280x720".to_owned());
            cfg.upscale_mode = PresentUpscaleMode::Fsr1;
            Some((DetectedEngine::Unknown, "Hades 预设 720p + FSR1 超分与大核调度 60 FPS"))
        }
        // Hollow Knight: Unity 2D
        "367520" => {
            cfg.fps_limit = Some(60);
            cfg.preset = TranslatorPreset::Performance;
            cfg.perf_profile = PerfProfile::Balanced;
            cfg.cpu_affinity = CpuAffinityMode::PerformanceCores;
            cfg.upscale_mode = PresentUpscaleMode::Cas;
            Some((DetectedEngine::Unity, "空洞骑士 Unity 预设 60 FPS 与 Fsync 低延迟同步"))
        }
        // Content Warning: Unity 3D online co-op
        "2881650" => {
            cfg.fps_limit = Some(40);
            cfg.render_scale = Some(75);
            cfg.upscale_mode = PresentUpscaleMode::Fsr1;
            cfg.preset = TranslatorPreset::Performance;
            cfg.perf_profile = PerfProfile::Performance;
            cfg.cpu_affinity = CpuAffinityMode::PerformanceCores;
            Some((DetectedEngine::Unity, "Content Warning Unity 3D 预设 75% 缩放 + FSR1 超分与 40 FPS 稳帧"))
        }
        // Broforce: Unity 2D pixel
        "274190" => {
            cfg.fps_limit = Some(60);
            cfg.preset = TranslatorPreset::Stable;
            cfg.perf_profile = PerfProfile::Balanced;
            Some((DetectedEngine::Unity, "武装原型 Unity 2D 预设稳定转译与 60 FPS 锁帧"))
        }
        // Slay the Spire / Vampire Survivors
        "646570" | "1794680" => {
            cfg.fps_limit = Some(60);
            cfg.perf_profile = PerfProfile::Battery;
            cfg.upscale_mode = PresentUpscaleMode::Cas;
            Some((DetectedEngine::Unknown, "轻量独立策略/肉鸽预设 60 FPS 长续航档"))
        }
        // Heavy AAA titles: Elden Ring / Cyberpunk 2077
        "1245620" | "1091500" => {
            configure_heavy_game(cfg);
            cfg.preset = TranslatorPreset::Performance;
            Some((DetectedEngine::Dx9Legacy, "3A 重负载已预设 720p + 75% 缩放 + FSR1 超分 + RTX 3060 伪装 + DXVK Async + 30 FPS 控温稳帧"))
        }
        // UE5 flagship D3D12 titles: Black Myth: Wukong, Palworld, Expedition 33, SILENT HILL 2, TEKKEN 8, Oblivion Remastered
        "2358720" | "1623730" | "1903340" | "2124490" | "1778820" | "2623190" => {
            configure_unreal5(cfg);
            Some((DetectedEngine::Unreal5, "UE5 旗舰 D3D12 预设 720p + 75% FSR1 + VKD3D 12_1 + 标量 TSO 安全 + RTX 3060 伪装 + 30 FPS 稳帧"))
        }
        // ELDEN RING NIGHTREIGN (D3D12 + EOS EAC offline)
        "2622380" => {
            configure_heavy_game(cfg);
            cfg.preset = TranslatorPreset::Default;
            cfg.vkd3d = true;
            cfg.eac_offline = true;
            Some((DetectedEngine::Unknown, "黑夜君临 D3D12 预设 720p + 75% FSR1 + EAC 离线启动 + 标量 TSO 安全 + 30 FPS 控温"))
        }
        _ => None,
    }
}

/// Automatic settings for a resolved Windows executable. Unknown games inherit the normal
/// store defaults. Only use the recommendation's performance settings on an ordinary launch.
pub fn installed_config(steam_app_id: Option<&str>, install_dir: &Path, tier: GpuTier) -> Option<GameConfig> {
    if !install_dir.is_dir() {
        return None;
    }
    let suggestion = suggest_config(steam_app_id, Some(install_dir), tier);
    if suggestion.matched_app_id.is_none() && suggestion.engine == DetectedEngine::Unknown {
        return None;
    }
    let recommended = suggestion.config;
    Some(GameConfig {
        preset: recommended.preset,
        fps_limit: recommended.fps_limit,
        resolution: recommended.resolution,
        display_mode: recommended.display_mode,
        render_scale: recommended.render_scale,
        upscale_mode: recommended.upscale_mode,
        perf_profile: recommended.perf_profile,
        cpu_affinity: recommended.cpu_affinity,
        sync_mode: recommended.sync_mode,
        dxvk_async: recommended.dxvk_async,
        ..GameConfig::default()
    })
}

/// Produce a tailored [`GameConfig`] recommendation from an optional Steam AppID, install dir, and [`GpuTier`].
pub fn suggest_config(
    game_id: Option<&str>,
    install_dir: Option<&Path>,
    tier: GpuTier,
) -> GamePresetSuggestion {
    let dir_engine = install_dir.map(detect_engine).unwrap_or(DetectedEngine::Unknown);
    let trimmed_id = game_id.map(str::trim).filter(|s| !s.is_empty());

    let mut cfg = GameConfig { sync_mode: WineSyncMode::Fsync, ..GameConfig::default() };
    if let Some(id) = trimmed_id
        && let Some((known_engine, app_note)) = apply_app_preset(id, &mut cfg)
    {
        let engine = if dir_engine != DetectedEngine::Unknown {
            dir_engine
        } else {
            known_engine
        };
        let mut reasons = vec![app_note.to_owned()];
        apply_tier_adjustments(&mut cfg, tier, &mut reasons);
        return GamePresetSuggestion {
            engine,
            matched_app_id: Some(id.to_owned()),
            summary: format!("已匹配游戏 {id}（{}）推荐方案", engine.display_name()),
            reasons,
            config: cfg,
        };
    }

    let mut reasons = Vec::new();
    match dir_engine {
        DetectedEngine::Unreal5 => {
            configure_unreal5(&mut cfg);
            reasons.push("检测到 Unreal Engine 5：启用 720p + 75% FSR1 + VKD3D 12_1 + 标量 TSO 安全预设 + RTX 3060 伪装，30 FPS 控温稳帧。".to_owned());
        }
        DetectedEngine::Unreal4Or5 => {
            cfg.preset = TranslatorPreset::Default;
            cfg.resolution = Some("1280x720".to_owned());
            cfg.render_scale = Some(75);
            cfg.upscale_mode = PresentUpscaleMode::Fsr1;
            cfg.fps_limit = Some(40);
            cfg.perf_profile = PerfProfile::Performance;
            cfg.cpu_affinity = CpuAffinityMode::PerformanceCores;
            cfg.dxvk_async = Some(true);
            reasons.push("检测到 Unreal Engine 4/5：启用 720p + 75% 渲染缩放 + 单通 FSR1 + DXVK Async 与标量 TSO 安全预设，40 FPS 兼顾流畅与温控。".to_owned());
        }
        DetectedEngine::Unity => {
            cfg.preset = TranslatorPreset::Performance;
            cfg.fps_limit = Some(60);
            cfg.render_scale = Some(75);
            cfg.upscale_mode = PresentUpscaleMode::Fsr1;
            cfg.perf_profile = PerfProfile::Balanced;
            cfg.cpu_affinity = CpuAffinityMode::PerformanceCores;
            cfg.dxvk_async = Some(true);
            reasons.push("检测到 Unity 引擎：启用 Fsync + 大核调度 + FSR1 超分 + DXVK Async，降低着色器与 GC 卡顿。".to_owned());
        }
        DetectedEngine::Godot => {
            cfg.preset = TranslatorPreset::Default;
            cfg.fps_limit = Some(60);
            cfg.upscale_mode = PresentUpscaleMode::Cas;
            cfg.perf_profile = PerfProfile::Balanced;
            reasons.push("检测到 Godot 引擎：启用 60 FPS 稳帧与 CAS 自适应锐化。".to_owned());
        }
        DetectedEngine::VisualNovel => {
            cfg.preset = TranslatorPreset::Stable;
            cfg.fps_limit = Some(60);
            cfg.perf_profile = PerfProfile::Battery;
            cfg.upscale_mode = PresentUpscaleMode::Cas;
            reasons.push("检测到文字冒险 / Visual Novel（Ren'Py / KiriKiri / Live2D 等）：启用稳定转译、CAS 文本清晰锐化与节能 60 FPS 稳帧控温。".to_owned());
        }
        DetectedEngine::RpgMaker => {
            cfg.preset = TranslatorPreset::Stable;
            cfg.fps_limit = Some(60);
            cfg.perf_profile = PerfProfile::Battery;
            cfg.upscale_mode = PresentUpscaleMode::Cas;
            reasons.push("检测到 RPG Maker / NW.js：切换稳定转译预设并启用节能控温 60 FPS 档。".to_owned());
        }
        DetectedEngine::Indie2D => {
            cfg.preset = TranslatorPreset::Default;
            cfg.fps_limit = Some(60);
            cfg.perf_profile = PerfProfile::Balanced;
            cfg.upscale_mode = PresentUpscaleMode::Cas;
            reasons.push("检测到独立 2D 游戏（LÖVE2D / GameMaker / MonoGame）：启用 60 FPS 稳帧、Fsync 同步与 CAS 锐化。".to_owned());
        }
        DetectedEngine::Source => {
            cfg.preset = TranslatorPreset::Performance;
            cfg.resolution = Some("1280x720".to_owned());
            cfg.fps_limit = Some(60);
            cfg.perf_profile = PerfProfile::Balanced;
            cfg.cpu_affinity = CpuAffinityMode::PerformanceCores;
            cfg.upscale_mode = PresentUpscaleMode::Cas;
            reasons.push("检测到 Source 引擎：启用 Fsync 与大核绑定 60 FPS 流畅运行。".to_owned());
        }
        DetectedEngine::Dx9Legacy => {
            cfg.preset = TranslatorPreset::Compatibility;
            cfg.dxvk = true;
            cfg.fps_limit = Some(60);
            cfg.upscale_mode = PresentUpscaleMode::Cas;
            reasons.push("检测到 DirectX 9 传统游戏：保持 DXVK 转译，选用兼容转译预设提升稳定性。".to_owned());
        }
        DetectedEngine::Unknown => {
            cfg.preset = TranslatorPreset::Default;
            cfg.fps_limit = Some(60);
            cfg.perf_profile = PerfProfile::Balanced;
            reasons.push("未检测到特定重型引擎特征：采用 Fsync + 60 FPS 均衡稳帧基线配置。".to_owned());
        }
    }
    apply_tier_adjustments(&mut cfg, tier, &mut reasons);
    if dir_engine == DetectedEngine::Unreal4Or5 && tier == GpuTier::Mali {
        cfg.vkd3d = false;
        reasons.push("天玑 Mali GPU + Unreal 4/5：默认关闭 VKD3D 并回落 DXVK D3D11（-dx11），大幅降低统一内存占用并规避 D3D12 首帧黑屏。".to_owned());
    }
    GamePresetSuggestion {
        engine: dir_engine,
        matched_app_id: None,
        summary: format!("{} 硬件自适应推荐方案（{}）", dir_engine.display_name(), tier.name()),
        reasons,
        config: cfg,
    }
}

fn apply_tier_adjustments(cfg: &mut GameConfig, tier: GpuTier, reasons: &mut Vec<String>) {
    // A recommended 720p budget is a height, not a request for a fixed 16:9 desktop.
    if cfg.resolution.is_some() {
        cfg.display_mode = Some(DisplayMode::Smart);
    }
    match tier {
        GpuTier::Mali => {
            // Keep PanVK AFBC enabled (None) for optimal bandwidth; recommend FSR1 when scaling < 100.
            if cfg.render_scale.is_some_and(|s| s < 100) && cfg.upscale_mode == PresentUpscaleMode::Auto {
                cfg.upscale_mode = PresentUpscaleMode::Fsr1;
            }
            if cfg.render_scale.is_some() && cfg.dxvk_async.is_none() {
                cfg.dxvk_async = Some(true);
            }
            if cfg.render_scale.is_some() && cfg.gpu_spoof == GpuSpoofProfile::Native {
                cfg.gpu_spoof = GpuSpoofProfile::NvidiaRtx3060;
                reasons.push("天玑 Mali GPU：为重负载 3D 启用 RTX 3060 设备伪装，避免游戏因识别移动 PCI ID 锁定低画质或退化。".to_owned());
            }
            reasons.push("天玑 Mali GPU：保留 PanVK AFBC 压缩与 GLES2 单通超分，控制发热同时提升帧率。".to_owned());
        }
        GpuTier::AdrenoA6xx | GpuTier::AdrenoA7xx => {
            reasons.push("高通 Adreno 6/7xx：建议采用 Turnip 稳定模式与 Fsync 同步。".to_owned());
        }
        GpuTier::AdrenoA8xx => {
            reasons.push("高通 Adreno 8xx：高带宽 GMEM 架构，可兼顾高分辨率与高帧率。".to_owned());
        }
        GpuTier::Other => {
            reasons.push("通用 Vulkan 设备：启用标准兼容层与 Fsync 同步。".to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tmp(std::path::PathBuf);
    impl Tmp {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("lunet-presets-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn touch(&self, rel: &str) {
            let p = self.0.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, b"stub").unwrap();
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn automatic_720p_budget_keeps_the_panel_shape() {
        let title = Tmp::new("adaptive");
        let config = installed_config(Some("1145360"), &title.0, GpuTier::AdrenoA7xx).unwrap();
        assert_eq!(config.resolution.as_deref(), Some("1280x720"));
        assert_eq!(config.display_mode, Some(DisplayMode::Smart));
    }

    #[test]
    fn detects_engines_from_bounded_install_layout() {
        let u = Tmp::new("unity");
        u.touch("UnityPlayer.dll");
        u.touch("Game_Data/globalgamemanagers");
        assert_eq!(detect_engine(&u.0), DetectedEngine::Unity);

        let ue = Tmp::new("unreal");
        ue.touch("Engine/Binaries/Win64/CrashReportClient.exe");
        assert_eq!(detect_engine(&ue.0), DetectedEngine::Unreal4Or5);

        let ue5_utoc = Tmp::new("ue5-utoc");
        ue5_utoc.touch("Project/Content/Paks/pakchunk0-Windows.utoc");
        assert_eq!(detect_engine(&ue5_utoc.0), DetectedEngine::Unreal5);

        let ue5_sdk = Tmp::new("ue5-agility");
        ue5_sdk.touch("Engine/Binaries/Win64/CrashReportClient.exe");
        ue5_sdk.touch("Project/Binaries/Win64/D3D12/D3D12Core.dll");
        assert_eq!(detect_engine(&ue5_sdk.0), DetectedEngine::Unreal5);

        let unity_agility = Tmp::new("unity-agility");
        unity_agility.touch("UnityPlayer.dll");
        unity_agility.touch("D3D12/D3D12Core.dll");
        assert_eq!(detect_engine(&unity_agility.0), DetectedEngine::Unity);

        let ue5_prereq = Tmp::new("ue5-prereq");
        ue5_prereq.touch("Engine/Extras/Redist/en-us/UEPrereqSetup_x64.exe");
        assert_eq!(detect_engine(&ue5_prereq.0), DetectedEngine::Unreal5);

        let gd = Tmp::new("godot");
        gd.touch("game.pck");
        assert_eq!(detect_engine(&gd.0), DetectedEngine::Godot);

        let rm = Tmp::new("rpgmaker");
        rm.touch("Game.rgss3a");
        assert_eq!(detect_engine(&rm.0), DetectedEngine::RpgMaker);

        let src = Tmp::new("source");
        src.touch("bin/vstdlib.dll");
        assert_eq!(detect_engine(&src.0), DetectedEngine::Source);

        let renpy = Tmp::new("renpy");
        renpy.touch("renpy/common.pyo");
        renpy.touch("game/archive.rpa");
        assert_eq!(detect_engine(&renpy.0), DetectedEngine::VisualNovel);

        let krkr = Tmp::new("krkr");
        krkr.touch("data.xp3");
        assert_eq!(detect_engine(&krkr.0), DetectedEngine::VisualNovel);

        let gm = Tmp::new("gamemaker");
        gm.touch("data.win");
        assert_eq!(detect_engine(&gm.0), DetectedEngine::Indie2D);

        let love = Tmp::new("love2d");
        love.touch("love.dll");
        assert_eq!(detect_engine(&love.0), DetectedEngine::Indie2D);
    }

    #[test]
    fn suggest_config_handles_known_appid_and_unreal_mali() {
        let s = suggest_config(Some("2881650"), None, GpuTier::Mali);
        assert_eq!(s.matched_app_id.as_deref(), Some("2881650"));
        assert_eq!(s.engine, DetectedEngine::Unity);
        assert_eq!(s.config.upscale_mode, PresentUpscaleMode::Fsr1);
        assert_eq!(s.config.render_scale, Some(75));
        assert!(!s.reasons.is_empty());

        let ue = Tmp::new("ue-mali");
        ue.touch("Engine/Binaries/Win64/UE4Game.exe");
        let u_s = suggest_config(None, Some(&ue.0), GpuTier::Mali);
        assert_eq!(u_s.engine, DetectedEngine::Unreal4Or5);
        assert_eq!(u_s.config.fps_limit, Some(40));
        assert_eq!(u_s.config.upscale_mode, PresentUpscaleMode::Fsr1);
        assert_eq!(u_s.config.dxvk_async, Some(true));
        assert_eq!(u_s.config.gpu_spoof, GpuSpoofProfile::NvidiaRtx3060);
        assert!(!u_s.config.vkd3d);
        assert_eq!(u_s.config.preset, TranslatorPreset::Default);

        let ue5 = Tmp::new("ue5-mali");
        ue5.touch("Engine/Binaries/Win64/CrashReportClient.exe");
        ue5.touch("b1/Binaries/Win64/D3D12/D3D12Core.dll");
        let ue5_s = suggest_config(None, Some(&ue5.0), GpuTier::Mali);
        assert_eq!(ue5_s.engine, DetectedEngine::Unreal5);
        assert!(ue5_s.config.vkd3d, "UE5 must keep VKD3D enabled on Dual-ICD Mali");
        assert_eq!(ue5_s.config.preset, TranslatorPreset::Default);
        assert_eq!(ue5_s.config.fps_limit, Some(30));
        assert_eq!(ue5_s.config.gpu_spoof, GpuSpoofProfile::NvidiaRtx3060);
        assert_eq!(ue5_s.config.env.get("VKD3D_FEATURE_LEVEL").map(String::as_str), Some("12_1"));

        let wukong = suggest_config(Some("2358720"), None, GpuTier::Mali);
        assert_eq!(wukong.engine, DetectedEngine::Unreal5);
        assert_eq!(wukong.config, ue5_s.config);
        assert!(wukong.config.vkd3d);
        assert_eq!(wukong.config.env.get("VKD3D_FEATURE_LEVEL").map(String::as_str), Some("12_1"));

        let vn = Tmp::new("vn-adreno");
        vn.touch("data.xp3");
        let vn_s = suggest_config(None, Some(&vn.0), GpuTier::AdrenoA7xx);
        assert_eq!(vn_s.engine, DetectedEngine::VisualNovel);
        assert_eq!(vn_s.config.preset, TranslatorPreset::Stable);
        assert_eq!(vn_s.config.fps_limit, Some(60));
        assert_eq!(vn_s.config.perf_profile, PerfProfile::Battery);
        assert_eq!(vn_s.config.upscale_mode, PresentUpscaleMode::Cas);
    }
}
