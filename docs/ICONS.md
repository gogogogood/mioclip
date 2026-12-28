# MioClip 图标系统规范与图标库指南 (ICONS.md)

本文档说明 MioClip（**v0.6.0 · NSH `0.11.1`**）支持的全部 6 类图标来源、设计规范与新增内置图标的开发流程。

---

## 1. 六种图标模式与适用范围

统一渲染入口位于 [`crates/mioclip-app/src/ui/icons/mod.rs`](../crates/mioclip-app/src/ui/icons/mod.rs)（`render_resolved_icon`），底层基于 NSH `0.11.1` 的 `svg` / `image` 原语跨平台渲染（Windows Direct2D / macOS Metal）。

| 优先级 / 模式 | 语法示例 | 适用位置 | 说明与限制 |
| :--- | :--- | :--- | :--- |
| **1. 图文并显前缀** | `labeled:folder`、`labeled:appicon:<path>` | 动作条 / 工具条 / 子菜单 | 大小写不敏感。在按钮中并排绘制图标与标题（宽度按 `scale` 限幅至 `168 DIP`）；可与 `iconify:`、`appicon:`、内联 `<svg>` 组合使用；纯文本（`text`、`none`、`text:<label>`）不叠加前缀。JS `DynamicCommandItem.showTitle: true` 内部自动收敛为 `labeled:` |
| **2. 原生应用图标** | `appicon:C:\...\App.exe` / `appicon:/Applications/Code.app` | 动作条 / 工具条 / UI Engine v2（扩展管理列表默认禁用） | 后台异步提取（Windows/Linux 2 线程、macOS 1 线程）+ 256 条 LRU 缓存 + 40ms 合并响应式泵。Windows 通过 `IShellLinkW` 解析 `.lnk` 目标且**去除快捷方式角标**并拒绝 UNC/远程盘（32×32 PNG）；macOS 通过 `NSWorkspace::iconForFile` 提取 `.app` 根包图标（48×48 PNG）；Linux 解析 `.desktop` 并扫描 hicolor/pixmaps PNG |
| **3. Iconify 在线图标** | `iconify:solar:translate-bold` | 全局（含 UI 卡片） | 在线搜索与本地磁盘缓存（`local/icon-cache/`）+ 多镜像自动回退；未命中缓存时先回退至最接近的内置 `IconName` |
| **4. 内联 `<svg>` 与文件** | `<svg viewBox="0 0 24 24">...</svg>`、`file:icon.svg` | 全局 | 上限 **4 KiB**（`MAX_INLINE_SVG_BYTES`）、`1..=128` 个图元（`path`/`circle`/`ellipse`/`rect`/`line`/`polyline`/`polygon`）。自动拒绝 `<script>`、`<foreignObject>`、`<image>`、`<use>`、`javascript:`、`on*=`。支持 PopClip 修饰符 `preserve-color` / `preserve-color=1\|0`、`svg:` 前缀；未显式指定颜色时自动注入 `fill="currentColor"` 适配深浅色 |
| **5. 内置矢量图标库** | `translate`、`rocket`、`folder-plus` | 全局 | 内置 **125** 个 Lucide 风格线性图标（`stroke-width="2"`，`viewBox="0 0 24 24"`，`round` 端点与拐角），同时支持 `camelCase`、`kebab-case` 与常用别名（如 `cut`、`st`、`languages`、`ai`、`more`、`ellipsis`、`undo`、`redo`、`open-link`、`git-commit`） |
| **6. 纯文本 / 几何徽章** | `text:译`、`text`、`none`、`square filled AI` | 动作条 / 工具条 | `text:<label>` 显示自定义短标签（最多 16 字符）；`text` 或 `none` 强制显示动作标题；PopClip 几何徽章支持 `square [filled] <1..6 chars>`、`circle [filled] <1..6 chars>`、`monospaced <1..6 chars>` |

> 性能提示：在工具条子菜单与 UI 卡片中，`render_resolved_icon` 使用 `computed` 隔离单条 `appicon:` / `iconify:` 的缓存订阅，避免其他图标加载完成时连带重建已加载的位图节点（防止 Windows 端 `image` 重挂时闪烁）。

---

## 2. 内置 SVG 视觉规范

| 属性 | 标准值 | 说明 |
| :--- | :--- | :--- |
| `viewBox` | `0 0 24 24` | 居中对齐，留出 2px 安全边距 |
| `stroke-width` | `2` | 线性轮廓描边统一粗细 |
| `stroke-linecap` / `stroke-linejoin` | `round` / `round` | 圆润端点与拐角 |
| `fill` | `none` | 默认线性 Outline 风格 |
| `stroke` | `currentColor` | 自动跟随浅色 / 深色主题着墨 |

```xml
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
  <!-- SVG primitives -->
</svg>
```

---

## 3. 新增内置图标的开发流程

所有内置图标源码均位于 [`crates/mioclip-app/src/ui/icons/`](../crates/mioclip-app/src/ui/icons/)：

1. 在 `crates/mioclip-app/src/ui/icons/mod.rs` 的 `enum IconName` 中新增变体。
2. 在 `IconName::camel_name()` 中补充规范名称字符串（`resolve_icon_name` 自动兼容 `camelCase` 与 `kebab-case`）。
3. 在 `icon_body(name)` 中添加 24×24 SVG 内部图元片段（不含外层 `<svg>` 标签）。
4. 如需 PopClip 兼容别名，在 `resolve_icon_name()` 中追加匹配分支。
5. 若希望在图标选择器中暴露，同步加入 `crates/mioclip-app/src/ui/icon_picker.rs` 的分类列表。
6. 运行测试验证：
   ```powershell
   cargo test -p mioclip-app --lib -- ui::icons
   ```

---

## 4. 相关模块

- 图标渲染与 125 个 `IconName` 定义：[`crates/mioclip-app/src/ui/icons/mod.rs`](../crates/mioclip-app/src/ui/icons/mod.rs)
- 内联 SVG 校验与 PopClip 几何徽章合成：[`crates/mioclip-app/src/ui/icons/svg.rs`](../crates/mioclip-app/src/ui/icons/svg.rs)
- 跨平台原生 `appicon:` 提取与 LRU 缓存：[`crates/mioclip-app/src/backend/app_icon.rs`](../crates/mioclip-app/src/backend/app_icon.rs)
- Iconify 在线搜索与磁盘缓存：[`crates/mioclip-app/src/backend/iconify.rs`](../crates/mioclip-app/src/backend/iconify.rs)
- `labeled:` 前缀解析与按钮宽度计算：[`crates/mioclip-app/src/ui/action_bar/layout.rs`](../crates/mioclip-app/src/ui/action_bar/layout.rs)
