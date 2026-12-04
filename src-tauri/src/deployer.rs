use serde::{Deserialize, Serialize};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use crate::detector::detect_weasel_paths;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct DeployResult {
    pub success: bool,
    pub message: String,
    pub deployer_used: String,
}

// 全局互斥状态，防止并发多次调用 WeaselDeployer 导致死锁或文件争抢
static IS_DEPLOYING: AtomicBool = AtomicBool::new(false);

struct DeployGuard;
impl Drop for DeployGuard {
    fn drop(&mut self) {
        IS_DEPLOYING.store(false, Ordering::SeqCst);
    }
}

/// 执行 WeaselDeployer 命令（支持 /deploy 和 /sync 等参数），带互斥锁与超时保护
pub fn run_weasel_command(
    arg: &str,
    custom_deployer: Option<String>,
    success_msg: &str,
) -> DeployResult {
    #[cfg(target_os = "linux")]
    {
        if arg == "/sync" {
            return DeployResult {
                success: false,
                message: "当前系统不支持自动同步，请手动执行 Rime 词库同步工具".to_string(),
                deployer_used: String::new(),
            };
        }
    }

    // 1. 尝试获取互斥锁。如果已有部署任务正在进行，直接返回提示，避免重复执行争抢锁
    if IS_DEPLOYING
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return DeployResult {
            success: false,
            message: "小狼毫部署程序正在后台执行中，请耐心等待完成，请勿频繁重复点击！".to_string(),
            deployer_used: String::new(),
        };
    }

    let _guard = DeployGuard;

    let deployer_path = if let Some(p) = custom_deployer {
        if !p.trim().is_empty() && std::path::Path::new(&p).exists() {
            p
        } else {
            let (_, _, detected) = detect_weasel_paths();
            detected.unwrap_or_default()
        }
    } else {
        let (_, _, detected) = detect_weasel_paths();
        detected.unwrap_or_default()
    };

    if deployer_path.is_empty() || !std::path::Path::new(&deployer_path).exists() {
        return DeployResult {
            success: false,
            message: "未找到可用的部署程序，请检查输入法安装路径".to_string(),
            deployer_used: String::new(),
        };
    }

    // 2. 构造并启动子进程，设置 Windows CREATE_NO_WINDOW 标志避免控制台弹窗与标准流挂起
    let mut cmd = Command::new(&deployer_path);
    cmd.arg(arg);

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return DeployResult {
                success: false,
                message: format!("无法启动部署程序进程: {}", e),
                deployer_used: deployer_path,
            };
        }
    };

    // 3. 超时循环等待（小狼毫部署可能需重新编译词库，设置 45 秒超时上限），绝不永久阻塞主线程
    let start = Instant::now();
    let timeout = Duration::from_secs(45);
    let exit_status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    return DeployResult {
                        success: false,
                        message: "小狼毫部署超时（已等待超过 45 秒）。可能因输入法文件被某些程序独占占用，已自动停止等待。".to_string(),
                        deployer_used: deployer_path,
                    };
                }
                std::thread::sleep(Duration::from_millis(150));
            }
            Err(e) => {
                return DeployResult {
                    success: false,
                    message: format!("等待部署进程退出时出错: {}", e),
                    deployer_used: deployer_path,
                };
            }
        }
    };

    if exit_status.success() {
        DeployResult {
            success: true,
            message: success_msg.to_string(),
            deployer_used: deployer_path,
        }
    } else {
        DeployResult {
            success: false,
            message: format!("部署程序返回非零退出代码: {}", exit_status),
            deployer_used: deployer_path,
        }
    }
}

#[allow(unreachable_code)]
pub fn trigger_deploy(custom_deployer: Option<String>) -> DeployResult {
    #[cfg(target_os = "linux")]
    {
        return linux_trigger_deploy(custom_deployer);
    }
    #[cfg(not(target_os = "linux"))]
    {
        run_weasel_command(
            "/deploy",
            custom_deployer,
            "重新部署指令已发送，配置与词库已刷新！",
        )
    }
}

/// Linux 上真正重新编译 Rime 方案并通知输入法重载。
#[cfg(target_os = "linux")]
fn linux_trigger_deploy(custom_deployer: Option<String>) -> DeployResult {
    let (_, detected_user_dir, _) = detect_weasel_paths();
    let user_dir = detected_user_dir.unwrap_or_else(crate::detector::fallback_rime_user_dir);
    let dir = std::path::Path::new(&user_dir);

    // 修复旧版误把根目录 default.yaml 改名的问题
    crate::detector::restore_default_yaml_backup(&user_dir);

    // 清编译缓存 + 刷新部署标记，Rime 才会重新应用 custom 补丁
    let inst = dir.join("installation.yaml");
    if inst.exists() {
        let _ = std::fs::File::open(&inst)
            .and_then(|f| f.set_modified(std::time::SystemTime::now()));
    } else {
        let _ = std::fs::write(&inst, "installation_id: \"rimetune\"\n");
    }
    let build_dir = dir.join("build");
    let cached = build_dir.join("default.yaml");
    if cached.exists() {
        let _ = std::fs::remove_file(&cached);
    }
    let _ = std::fs::create_dir_all(&build_dir);

    // 直接用 rime_deployer 编译，比仅发 reload 信号可靠
    let mut compiled = "未找到方案编译工具".to_string();
    if let Some(bin) = ["/usr/bin/rime_deployer", "/usr/local/bin/rime_deployer"]
        .into_iter()
        .find(|p| std::path::Path::new(p).exists())
    {
        let shared = [
            "/usr/share/rime-data",
            "/usr/local/share/rime-data",
            "/usr/share/rime",
        ]
        .into_iter()
        .find(|d| std::path::Path::new(d).exists())
        .unwrap_or("/usr/share/rime-data");
        match Command::new(bin)
            .arg("--build")
            .arg(&user_dir)
            .arg(shared)
            .arg(&build_dir)
            .status()
        {
            Ok(s) if s.success() => compiled = "方案已重新编译".to_string(),
            Ok(s) => compiled = format!("方案编译返回 {}", s),
            Err(e) => compiled = format!("方案编译失败: {}", e),
        }
    }

    let mut cmds: Vec<(String, Vec<&str>)> = Vec::new();
    if let Some(p) = custom_deployer
        .filter(|p| !p.trim().is_empty() && std::path::Path::new(p).exists())
    {
        let args = if p.ends_with("fcitx-remote") || p.ends_with("fcitx5-remote") {
            vec!["-r"]
        } else if p.ends_with("/ibus") {
            vec!["restart"]
        } else {
            vec![]
        };
        cmds.push((p, args));
    } else {
        let bins: Vec<(&str, Vec<&str>)> = match crate::detector::linux_im_framework() {
            "fcitx" => vec![("/usr/bin/fcitx-remote", vec!["-r"])],
            "fcitx5" => vec![("/usr/bin/fcitx5-remote", vec!["-r"])],
            "ibus" => vec![("/usr/bin/ibus", vec!["restart"])],
            _ => vec![
                ("/usr/bin/fcitx-remote", vec!["-r"]),
                ("/usr/bin/fcitx5-remote", vec!["-r"]),
                ("/usr/bin/ibus", vec!["restart"]),
            ],
        };
        for (bin, args) in bins {
            if std::path::Path::new(bin).exists() {
                cmds.push((bin.to_string(), args));
            }
        }
    }

    let mut reload = String::new();
    for (bin, args) in &cmds {
        match Command::new(bin).args(args).status() {
            Ok(s) if s.success() => {
                reload = format!("已通过 {} 重载输入法", bin);
                break;
            }
            Ok(s) => reload = format!("{} 返回 {}", bin, s),
            Err(e) => reload = format!("无法执行 {}: {}", bin, e),
        }
    }
    if reload.is_empty() {
        reload = "未找到可自动重载的输入法，重启输入法后生效".to_string();
    }

    DeployResult {
        success: true,
        message: format!("配置已写入 {}；{}；{}", user_dir, compiled, reload),
        deployer_used: if compiled == "方案已重新编译" {
            "rime_deployer".to_string()
        } else {
            String::new()
        },
    }
}
