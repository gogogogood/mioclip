# MioClip 工程工具与维护指南 (TOOLS.md)

本文档汇总 MioClip 当前（**v0.6.0 · NSH `0.11.1`**）日常开发、诊断调试、数据同步、图标维护及跨平台打包发布的全部工程工具与命令。

> 注：用户侧的「快捷工具条（Tools Bar）」开发与扩展命令说明请参见 [RESULT_CARDS.md](RESULT_CARDS.md)。

---

## 1. 构建、测试与打包脚本 (`scripts/`)

| 脚本 / 命令 | 适用平台 | 用途说明 |
| :--- | :--- | :--- |
| `nsh run` | Windows / macOS | 启动开发模式（读取当前系统真实配置目录） |
| `nsh check` / `nsh test` | Windows / macOS | 纯 Rust NSH 应用检查与无头 UI 集成测试 |
| `cargo test --workspace` | 全平台 | 运行全部 5 个 crate 的单元与集成测试 |
| `cargo clippy --workspace --all-targets -- -D warnings` | 全平台 | 严格静态检查（零警告门禁） |
| [`scripts/dev.ps1`](../scripts/dev.ps1) / [`dev.bat`](../scripts/dev.bat) | Windows | 运行调试构建或快速执行诊断探针（`-Example <name>`） |
| [`scripts/build-exe.ps1`](../scripts/build-exe.ps1) | Windows | 快速构建本地调试版 `target/debug/MioClip.exe` |
| [`scripts/package-windows.ps1`](../scripts/package-windows.ps1) | Windows | 打包 Windows Release Zip 与 Inno Setup 安装包（含 `mioclip://`、`.mioclipextz` / `.miocliprules` 关联） |
| [`scripts/package-macos.sh`](../scripts/package-macos.sh) | macOS | 打包 macOS Apple Silicon (`arm64`) `.dmg` 镜像与协议/文件关联 |
| [`scripts/extract-release-notes.ps1`](../scripts/extract-release-notes.ps1) | Windows | 从 `CHANGELOG.md` 提取指定版本发布说明 |
| [`scripts/winget-initial-manifest.ps1`](../scripts/winget-initial-manifest.ps1) | Windows | 生成 WinGet 初始清单（`ManifestVersion 1.28.0`） |

---

## 2. 诊断探针与验证工具 (`examples/`)

| 工具 | 源码位置 | 运行方式 | 核心用途 |
| :--- | :--- | :--- | :--- |
| **`clipprobe`** | [`crates/mioclip-core/examples/clipprobe.rs`](../crates/mioclip-core/examples/clipprobe.rs) | `scripts\dev.bat -Example clipprobe` | 诊断剪贴板占用程序、锁争用耗时与 OLE 读取链路 |
| **`spike`** | [`crates/mioclip-core/examples/spike.rs`](../crates/mioclip-core/examples/spike.rs) | `scripts\dev.bat -Example spike` | 实测单次划词链路每一层（Win32/MSAA/UIA/OLE）结果与耗时 |
| **`hooktest`** | [`crates/mioclip-core/examples/hooktest.rs`](../crates/mioclip-core/examples/hooktest.rs) | `scripts\dev.bat -Example hooktest` | 自检底层全局鼠标钩子延迟与拖拽/双击状态机 |
| **`corpus`** | [`crates/mioclip-ext/examples/corpus.rs`](../crates/mioclip-ext/examples/corpus.rs) | `scripts\dev.bat -Example corpus` | 批量验证 PopClip/MioClip 扩展清单解析、正则编译与动作映射 |

---

## 3. 性能基准测试 (`benches/`)

| 基准 | 源码位置 | 运行方式 | 用途 |
| :--- | :--- | :--- | :--- |
| 核心规则与 TLD 压测 | [`crates/mioclip-core/benches/core_benchmarks.rs`](../crates/mioclip-core/benches/core_benchmarks.rs) | `cargo bench -p mioclip-core` | 压测 URL 规则双遍匹配、通配符与正则缓存吞吐量 |
| 实体检测压测 | [`crates/mioclip-ext/benches/detect_benchmarks.rs`](../crates/mioclip-ext/benches/detect_benchmarks.rs) | `cargo bench -p mioclip-ext` | 压测复杂文本中 URL、邮箱与路径匹配性能 |

---

## 4. 数据维护与图标维护

- **IANA 顶级域名同步**：运行 `python scripts/update_tld.py`，拉取最新 Root Zone TLD 列表并重新生成 [`crates/mioclip-core/src/tld.rs`](../crates/mioclip-core/src/tld.rs) 二分查找表。
- **图标库维护**：详见 [`docs/ICONS.md`](ICONS.md)（维护位置已迁移至 `crates/mioclip-app/src/ui/icons/`）。
