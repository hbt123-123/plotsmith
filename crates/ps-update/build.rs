//! 构建时把仓库标识写入二进制（取 CI 的 `PLOTSMITH_UPDATE_REPO`），
//! 使 Fork/改名后的仓库默认指向自己的 Release 更新源。
fn main() {
    println!("cargo:rerun-if-env-changed=PLOTSMITH_UPDATE_REPO");
    if let Ok(repo) = std::env::var("PLOTSMITH_UPDATE_REPO") {
        let repo = repo.trim();
        if !repo.is_empty() {
            println!("cargo:rustc-env=PLOTSMITH_BUILD_REPO={repo}");
        }
    }
}
