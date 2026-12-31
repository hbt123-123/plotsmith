#!/usr/bin/env python3
"""生成 Release 更新清单 `update.json`。

用法（在仓库根目录）::

    VERSION=0.1.42 TAG=v0.1.42 GITHUB_REPOSITORY=owner/repo \
        python3 tools/gen_update_manifest.py dist

脚本会扫描 `dist/` 下存在的平台压缩包，计算 SHA-256 并写入 `dist/update.json`；
缺失的平台自动跳过，因此可以先发布 Windows/Linux，等 macOS 构建完成后再补传。
"""
from __future__ import annotations

import hashlib
import json
import os
import pathlib
import sys
from datetime import datetime, timezone

# 平台标识（与 ps-update 的 platform_key 一致）→ 发布包文件名
ARCHIVES = {
    "windows-x86_64": "plotsmith-windows-x64.zip",
    "linux-x86_64": "plotsmith-linux-x64.tar.gz",
    "macos-aarch64": "plotsmith-macos-arm64.tar.gz",
}


def main() -> int:
    dist = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else "dist")
    version = os.environ["VERSION"]
    tag = os.environ["TAG"]
    repo = os.environ["GITHUB_REPOSITORY"]

    assets = {}
    for platform, name in ARCHIVES.items():
        path = dist / name
        if not path.is_file():
            print(f"skip missing asset: {name}", file=sys.stderr)
            continue
        data = path.read_bytes()
        assets[platform] = {
            "url": f"https://github.com/{repo}/releases/download/{tag}/{name}",
            "sha256": hashlib.sha256(data).hexdigest(),
            "size": len(data),
        }

    if not assets:
        raise SystemExit("没有可用的发布包")

    notes = (os.environ.get("NOTES") or "").strip() or f"PlotSmith {version} 自动构建"
    manifest = {
        "version": version,
        "pub_date": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "notes": notes,
        "assets": assets,
    }
    out = dist / "update.json"
    out.write_text(json.dumps(manifest, ensure_ascii=False, indent=2), encoding="utf-8")
    print(json.dumps(manifest, ensure_ascii=False, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
