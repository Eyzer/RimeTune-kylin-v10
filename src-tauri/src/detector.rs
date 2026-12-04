use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[cfg(windows)]
use winreg::enums::*;
#[cfg(windows)]
use winreg::RegKey;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct GrammarModelItem {
    pub name: String,
    pub filename: String,
    pub size_bytes: u64,
    pub size_formatted: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct EnvironmentStatus {
    pub weasel_installed: bool,
    pub weasel_version: String,
    pub weasel_root: String,
    pub deployer_path: String,
    pub rime_user_dir: String,
    pub is_rime_ice_detected: bool,
    pub active_schema_id: String,
    pub active_schema_name: String,
    pub patch_files_found: Vec<String>,
    pub total_phrases_count: usize,
    pub recommended_phrase_file: String,
    pub is_double_pinyin: bool,
    pub available_grammar_models: Vec<GrammarModelItem>,
}

/// 优先按正在运行的输入法框架判断，避免麒麟自带 fcitx4 被误判成 fcitx5 / ibus。
#[cfg(target_os = "linux")]
pub(crate) fn linux_im_framework() -> &'static str {
    let mut running = [false; 3];
    if let Ok(entries) = std::fs::read_dir("/proc") {
        for e in entries.flatten() {
            match std::fs::read_to_string(e.path().join("comm"))
                .unwrap_or_default()
                .trim()
            {
                "fcitx" => running[0] = true,
                "fcitx5" => running[1] = true,
                "ibus-daemon" => running[2] = true,
                _ => {}
            }
        }
    }
    if running[1] || (!running[0] && Path::new("/usr/bin/fcitx5-remote").exists()) {
        return "fcitx5";
    }
    if running[0] || Path::new("/usr/bin/fcitx-remote").exists() {
        return "fcitx";
    }
    if running[2] || Path::new("/usr/bin/ibus").exists() {
        return "ibus";
    }
    ""
}

#[cfg(target_os = "linux")]
fn linux_default_rime_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    let xdg = std::env::var("XDG_CONFIG_HOME").unwrap_or_else(|_| format!("{}/.config", home));
    match linux_im_framework() {
        "fcitx" => PathBuf::from(&xdg).join("fcitx/rime"),
        "ibus" => PathBuf::from(&xdg).join("ibus/rime"),
        _ => PathBuf::from(&home).join(".local/share/fcitx5/rime"),
    }
}

/// 扫描 Linux 常见 Rime 用户目录，框架对应的目录排在最前。
#[cfg(target_os = "linux")]
fn linux_rime_dir() -> Option<String> {
    let home = std::env::var("HOME").ok()?;
    let xdg = std::env::var("XDG_CONFIG_HOME").unwrap_or_else(|_| format!("{}/.config", home));
    let mut candidates = vec![linux_default_rime_dir()];
    candidates.extend([
        PathBuf::from(&xdg).join("fcitx/rime"),
        PathBuf::from(&home).join(".fcitx/rime"),
        PathBuf::from(&home).join(".local/share/fcitx/rime"),
        PathBuf::from(&home).join(".local/share/fcitx5/rime"),
        PathBuf::from(&xdg).join("fcitx5/rime"),
        PathBuf::from(&xdg).join("ibus/rime"),
        PathBuf::from(&home).join(".config/ibus/rime"),
        PathBuf::from(&home).join(".rime"),
        PathBuf::from(&xdg).join("rime"),
    ]);
    for parent in [PathBuf::from(&xdg), PathBuf::from(&home).join(".local/share")] {
        if let Ok(entries) = std::fs::read_dir(&parent) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() && p.file_name().and_then(|n| n.to_str()) == Some("rime") {
                    candidates.push(p);
                }
            }
        }
    }
    for c in &candidates {
        if c.is_dir()
            && (c.join("default.yaml").exists()
                || c.join("default.custom.yaml").exists()
                || c.join("installation.yaml").exists())
        {
            return Some(c.to_string_lossy().to_string());
        }
    }
    candidates
        .into_iter()
        .find(|c| c.is_dir())
        .map(|c| c.to_string_lossy().to_string())
}

/// 修复旧版误把根目录 default.yaml 改名的问题
#[cfg(target_os = "linux")]
pub(crate) fn restore_default_yaml_backup(user_dir: &str) {
    let dir = Path::new(user_dir);
    let generated = dir.join("default.yaml");
    let backup = dir.join("default.yaml.rimetune-bak");
    if !generated.exists() && backup.exists() {
        let _ = std::fs::rename(backup, generated);
    }
}

/// Rime 用户目录兜底：支持 RIME_USER_DIR 手动指定；Linux 不再回退到 Windows 的 APPDATA。
#[allow(unreachable_code)]
pub fn fallback_rime_user_dir() -> String {
    if let Ok(dir) = std::env::var("RIME_USER_DIR") {
        if !dir.trim().is_empty() {
            return dir.trim().to_string();
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(d) = linux_rime_dir() {
            return d;
        }
        return linux_default_rime_dir().to_string_lossy().to_string();
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var("HOME").unwrap_or_default();
        return PathBuf::from(&home).join("Library/Rime").to_string_lossy().to_string();
    }
    #[cfg(windows)]
    {
        return std::env::var("APPDATA")
            .map(|a| PathBuf::from(a).join("Rime").to_string_lossy().to_string())
            .unwrap_or_default();
    }
    String::new()
}

pub fn detect_weasel_paths() -> (Option<String>, Option<String>, Option<String>) {
    let mut weasel_root: Option<String> = None;
    let mut user_dir: Option<String> = None;

    #[cfg(windows)]
    {
        let subkeys = [
            (HKEY_CURRENT_USER, r"Software\Rime\Weasel"),
            (HKEY_LOCAL_MACHINE, r"Software\WOW6432Node\Rime\Weasel"),
            (HKEY_LOCAL_MACHINE, r"Software\Rime\Weasel"),
        ];

        for (hkey, subkey) in &subkeys {
            if let Ok(key) = RegKey::predef(*hkey).open_subkey(subkey) {
                if weasel_root.is_none() {
                    if let Ok(val) = key.get_value::<String, _>("WeaselRoot") {
                        if !val.trim().is_empty() && Path::new(&val).exists() {
                            weasel_root = Some(val);
                        }
                    }
                }
                if weasel_root.is_none() {
                    if let Ok(val) = key.get_value::<String, _>("InstallDir") {
                        if !val.trim().is_empty() && Path::new(&val).exists() {
                            weasel_root = Some(val);
                        }
                    }
                }
                if user_dir.is_none() {
                    if let Ok(val) = key.get_value::<String, _>("RimeUserDir") {
                        if !val.trim().is_empty() && Path::new(&val).exists() {
                            user_dir = Some(val);
                        }
                    }
                }
            }
        }

        if user_dir.is_none() {
            if let Ok(appdata) = std::env::var("APPDATA") {
                let p = PathBuf::from(appdata).join("Rime");
                if p.exists() {
                    user_dir = Some(p.to_string_lossy().to_string());
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME") {
            let rime_dir = PathBuf::from(&home).join("Library/Rime");
            if rime_dir.exists() {
                user_dir = Some(rime_dir.to_string_lossy().to_string());
            }
        }
        let squirrel_app = Path::new("/Library/Input Methods/Squirrel.app");
        if squirrel_app.exists() {
            weasel_root = Some(squirrel_app.to_string_lossy().to_string());
        }
    }

    #[cfg(target_os = "linux")]
    {
        if user_dir.is_none() {
            user_dir = linux_rime_dir();
        }
    }

    let mut deployer: Option<String> = None;

    #[cfg(windows)]
    {
        if let Some(ref root) = weasel_root {
            let p = PathBuf::from(root).join("WeaselDeployer.exe");
            if p.exists() {
                deployer = Some(p.to_string_lossy().to_string());
            }
        }

        if deployer.is_none() {
            let candidates = [
                r"C:\Program Files\Rime\weasel-0.17.0\WeaselDeployer.exe",
                r"C:\Program Files\Rime\weasel-0.16.3\WeaselDeployer.exe",
                r"C:\Program Files\Rime\weasel-0.16.2\WeaselDeployer.exe",
                r"C:\Program Files\Rime\weasel-0.16.1\WeaselDeployer.exe",
                r"C:\Program Files\Rime\weasel-0.16.0\WeaselDeployer.exe",
                r"C:\Program Files (x86)\Rime\weasel-0.16.3\WeaselDeployer.exe",
                r"C:\Program Files (x86)\Rime\weasel-0.16.2\WeaselDeployer.exe",
                r"C:\Program Files (x86)\Rime\weasel-0.16.1\WeaselDeployer.exe",
                r"C:\Program Files (x86)\Rime\weasel-0.16.0\WeaselDeployer.exe",
                r"C:\Program Files\Rime\WeaselDeployer.exe",
                r"C:\Program Files (x86)\Rime\WeaselDeployer.exe",
            ];
            for c in &candidates {
                if Path::new(c).exists() {
                    deployer = Some(c.to_string());
                    if weasel_root.is_none() {
                        if let Some(parent) = Path::new(c).parent() {
                            weasel_root = Some(parent.to_string_lossy().to_string());
                        }
                    }
                    break;
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        let squirrel_bin = Path::new("/Library/Input Methods/Squirrel.app/Contents/MacOS/Squirrel");
        if squirrel_bin.exists() {
            deployer = Some(squirrel_bin.to_string_lossy().to_string());
        }
    }

    #[cfg(target_os = "linux")]
    {
        for bin in &["/usr/bin/rime_deployer", "/usr/bin/fcitx-remote", "/usr/bin/fcitx5-remote"] {
            if Path::new(bin).exists() {
                deployer = Some(bin.to_string());
                break;
            }
        }
    }

    if user_dir.is_none() {
        let d = fallback_rime_user_dir();
        if !d.is_empty() {
            user_dir = Some(d);
        }
    }

    (weasel_root, user_dir, deployer)
}

pub fn inspect_environment() -> EnvironmentStatus {
    let (weasel_root_opt, user_dir_opt, deployer_opt) = detect_weasel_paths();
    let weasel_root = weasel_root_opt.unwrap_or_default();
    let deployer_path = deployer_opt.unwrap_or_default();
    let rime_user_dir = user_dir_opt.unwrap_or_else(fallback_rime_user_dir);
    // Linux 上找不到部署程序不代表环境不可用，以 Rime 用户目录为准
    let weasel_installed = if cfg!(target_os = "linux") {
        Path::new(&rime_user_dir).is_dir() || !deployer_path.is_empty()
    } else {
        !deployer_path.is_empty()
    };

    let mut weasel_version = String::new();
    if !weasel_root.is_empty() {
        let p = Path::new(&weasel_root);
        if let Some(fname) = p.file_name() {
            let s = fname.to_string_lossy();
            if s.starts_with("weasel-") {
                weasel_version = s.replace("weasel-", "");
            }
        }
    }
    if weasel_version.is_empty() && weasel_installed {
        weasel_version = "0.17.x".to_string();
    }

    let user_path = Path::new(&rime_user_dir);
    let is_rime_ice_detected = user_path.join("rime_ice.schema.yaml").exists()
        || user_path.join("rime_frost.schema.yaml").exists()
        || user_path.join("rime_mint.schema.yaml").exists()
        || user_path.join("wanxiang.schema.yaml").exists();

    // 查找已存在的 custom.yaml 补丁文件
    let mut patch_files_found = Vec::new();
    if user_path.exists() {
        if let Ok(entries) = std::fs::read_dir(user_path) {
            for entry in entries.flatten() {
                let path = entry.path();
                if let Some(name) = path.file_name() {
                    let s = name.to_string_lossy();
                    if s.ends_with(".custom.yaml") {
                        patch_files_found.push(s.to_string());
                    }
                }
            }
        }
    }

    // 探测当前激活的输入方案
    let mut detected_id_opt: Option<String> = None;

    // 1. 优先从 default.custom.yaml 获取用户当前配置的第一方案
    let default_custom = user_path.join("default.custom.yaml");
    if default_custom.exists() {
        if let Ok(content) = std::fs::read_to_string(&default_custom) {
            if let Ok(val) = serde_yaml::from_str::<serde_yaml::Value>(&content) {
                if let Some(patch) = val.get("patch") {
                    if let Some(schema_list) = patch.get("schema_list").and_then(|l| l.as_sequence()) {
                        if let Some(first) = schema_list.first() {
                            if let Some(schema) = first.get("schema").and_then(|s| s.as_str()) {
                                detected_id_opt = Some(schema.to_string());
                            }
                        }
                    }
                    if detected_id_opt.is_none() {
                        if let Some(map) = patch.as_mapping() {
                            for (k, v) in map {
                                if let Some(k_str) = k.as_str() {
                                    if k_str.contains("schema_list") && k_str.contains("@0") {
                                        if let Some(s) = v.get("schema").and_then(|s| s.as_str()) {
                                            detected_id_opt = Some(s.to_string());
                                            break;
                                        } else if let Some(s) = v.as_str() {
                                            detected_id_opt = Some(s.to_string());
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // 2. 其次从 default.yaml 获取默认第一方案
    if detected_id_opt.is_none() {
        let default_yaml = user_path.join("default.yaml");
        if default_yaml.exists() {
            if let Ok(content) = std::fs::read_to_string(&default_yaml) {
                if let Ok(val) = serde_yaml::from_str::<serde_yaml::Value>(&content) {
                    if let Some(schema_list) = val.get("schema_list").and_then(|l| l.as_sequence()) {
                        if let Some(first) = schema_list.first() {
                            if let Some(schema) = first.get("schema").and_then(|s| s.as_str()) {
                                detected_id_opt = Some(schema.to_string());
                            }
                        }
                    }
                }
            }
        }
    }

    // 3. 再次从用户目录直接存在的方案文件推断
    if detected_id_opt.is_none() {
        let candidates = [
            ("rime_frost.schema.yaml", "rime_frost"),
            ("rime_mint.schema.yaml", "rime_mint"),
            ("wanxiang.schema.yaml", "wanxiang"),
            ("rime_ice.schema.yaml", "rime_ice"),
        ];
        for (file_name, id) in &candidates {
            if user_path.join(file_name).exists() {
                detected_id_opt = Some(id.to_string());
                break;
            }
        }
    }

    let active_schema_id = detected_id_opt.unwrap_or_else(|| "rime_ice".to_string());

    // 解析方案展示名称：优先从目标方案文件读 schema/name
    let mut active_schema_name = String::new();
    let schema_file = user_path.join(format!("{}.schema.yaml", active_schema_id));
    if schema_file.exists() {
        if let Ok(content) = std::fs::read_to_string(&schema_file) {
            if let Ok(val) = serde_yaml::from_str::<serde_yaml::Value>(&content) {
                if let Some(n) = val.get("schema").and_then(|s| s.get("name")).and_then(|v| v.as_str()) {
                    active_schema_name = n.to_string();
                }
            }
        }
    }

    if active_schema_name.is_empty() {
        active_schema_name = match active_schema_id.as_str() {
            "rime_frost" => "白霜拼音".to_string(),
            "rime_frost_double_pinyin" => "白霜·自然码双拼".to_string(),
            "rime_frost_double_pinyin_flypy" => "白霜·小鹤双拼".to_string(),
            "rime_frost_double_pinyin_mspy" => "白霜·微软双拼".to_string(),
            "rime_frost_double_pinyin_sogou" => "白霜·搜狗双拼".to_string(),
            "rime_frost_double_pinyin_ziguang" => "白霜·紫光双拼".to_string(),
            "rime_frost_double_pinyin_abc" => "白霜·智能ABC双拼".to_string(),
            "rime_frost_wubi86" => "白霜·五笔86".to_string(),
            "rime_frost_moqi_single_xh" => "白霜·墨奇音形".to_string(),
            "rime_mint" => "薄荷拼音".to_string(),
            "rime_mint_flypy" => "薄荷·小鹤双拼".to_string(),
            "wanxiang" => "万象拼音".to_string(),
            "wanxiang_t9" => "万象·九键拼音".to_string(),
            "wanxiang_t9i" => "万象·九键拼音i".to_string(),
            "wanxiang_english" => "万象·英文输入".to_string(),
            "rime_ice" => "雾凇拼音".to_string(),
            "double_pinyin_flypy" => "小鹤双拼".to_string(),
            "double_pinyin" => "自然码双拼".to_string(),
            "double_pinyin_mspy" => "微软双拼".to_string(),
            "melt_eng" => "英文输入".to_string(),
            "radical_pinyin" => "部件拆字".to_string(),
            "luna_pinyin" => "朙月拼音".to_string(),
            "terra_pinyin" => "地球拼音".to_string(),
            "wubi98_mint" => "五笔98·薄荷".to_string(),
            "wubi86_jidian" => "极点五笔86".to_string(),
            _ => active_schema_id.clone(),
        };
    }

    // 智能识别双拼方案与推荐的自定义短语文件
    let is_double_pinyin = crate::phrases::is_schema_double_pinyin(&active_schema_id, &rime_user_dir);
    let recommended_phrase_file = crate::phrases::get_recommended_phrase_file(&rime_user_dir, &active_schema_id);

    // 统计推荐短语文件的词条数（如果推荐文件不存在，尝试回退统计另一个存在的文件）
    let target_phrase_path = user_path.join(&recommended_phrase_file);
    let total_phrases_count = if target_phrase_path.exists() {
        crate::phrases::count_phrase_file_lines(&target_phrase_path)
    } else {
        let fallback_file = if recommended_phrase_file == "custom_phrase_double.txt" {
            "custom_phrase.txt"
        } else {
            "custom_phrase_double.txt"
        };
        crate::phrases::count_phrase_file_lines(&user_path.join(fallback_file))
    };

    let available_grammar_models = scan_grammar_models(&user_path);

    EnvironmentStatus {
        weasel_installed,
        weasel_version,
        weasel_root,
        deployer_path,
        rime_user_dir,
        is_rime_ice_detected,
        active_schema_id,
        active_schema_name,
        patch_files_found,
        total_phrases_count,
        recommended_phrase_file,
        is_double_pinyin,
        available_grammar_models,
    }
}

pub fn scan_grammar_models(user_path: &Path) -> Vec<GrammarModelItem> {
    let mut models = Vec::new();
    if !user_path.exists() {
        return models;
    }

    if let Ok(entries) = std::fs::read_dir(user_path) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
                    if ext.eq_ignore_ascii_case("gram") {
                        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                            let filename = path.file_name().and_then(|s| s.to_str()).unwrap_or_default().to_string();
                            let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
                            let size_formatted = if size_bytes >= 1024 * 1024 {
                                format!("{:.1} MB", size_bytes as f64 / (1024.0 * 1024.0))
                            } else if size_bytes >= 1024 {
                                format!("{:.1} KB", size_bytes as f64 / 1024.0)
                            } else {
                                format!("{} B", size_bytes)
                            };

                            models.push(GrammarModelItem {
                                name: stem.to_string(),
                                filename,
                                size_bytes,
                                size_formatted,
                            });
                        }
                    }
                }
            }
        }
    }

    // 排序：万象模型排前面，随后按名称字母排序
    models.sort_by(|a, b| {
        let a_wx = a.name.contains("wanxiang");
        let b_wx = b.name.contains("wanxiang");
        match (a_wx, b_wx) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            _ => a.name.cmp(&b.name),
        }
    });

    models
}

