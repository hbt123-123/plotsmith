//! 构建脚本：Windows 下把随包附带的 Mesa llvmpipe 软件渲染 DLL 复制到可执行文件旁，
//! 使无 GPU / 仅 OpenGL 1.1 的远程桌面与虚拟机也能直接启动 GUI（运行时自动设置环境变量）。

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let manifest = match std::env::var("CARGO_MANIFEST_DIR") {
        Ok(v) => PathBuf::from(v),
        Err(_) => return,
    };
    let src_dir = manifest.join("../../runtime/mesa");
    for name in ["opengl32.dll", "libgallium_wgl.dll", "dxil.dll"] {
        println!("cargo:rerun-if-changed={}", src_dir.join(name).display());
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let Ok(out_dir) = std::env::var("OUT_DIR") else {
        return;
    };
    let out = PathBuf::from(out_dir);
    // OUT_DIR 可能为 <target>/<profile>/build/<pkg>-<hash>/out（旧布局）或
    // <target>/<profile>/build/<pkg>/<hash>/out（新布局）；向上找到名为 PROFILE 的祖先目录。
    let profile = std::env::var("PROFILE").unwrap_or_default();
    let Some(profile_dir) = out
        .ancestors()
        .find(|p| p.file_name().and_then(|s| s.to_str()) == Some(profile.as_str()))
        .map(PathBuf::from)
    else {
        return;
    };
    for name in ["opengl32.dll", "libgallium_wgl.dll", "dxil.dll"] {
        let src = src_dir.join(name);
        let dst = profile_dir.join(name);
        let need_copy = match (std::fs::metadata(&src), std::fs::metadata(&dst)) {
            (Ok(s), Ok(d)) => s.len() != d.len(),
            (Ok(_), Err(_)) => true,
            _ => false,
        };
        if need_copy {
            if let Err(e) = std::fs::copy(&src, &dst) {
                println!(
                    "cargo:warning=复制 Mesa 软件渲染 DLL 失败（{} -> {}）：{e}",
                    src.display(),
                    dst.display()
                );
            }
        }
    }
}
