//! 让 Cargo 在 `PLOTSMITH_BUILD_VERSION` 变化时重新编译 `ps-core`，
//! 保证 `ps_core::version()` 与发布号一致（缓存恢复的构建目录也能正确重建）。
fn main() {
    println!("cargo:rerun-if-env-changed=PLOTSMITH_BUILD_VERSION");
}
