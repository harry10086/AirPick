<div align="center">

# AirPick

### 轻量原生 Windows 截图与图形编辑工具

**纯 Rust + Windows 原生 API + 纯 CPU 渲染——待机 0% CPU、常驻内存极低、按热键即刻截屏，自带类似 PicPick 的多标签独立图形编辑器。**

<p align="center">
  <a href="https://github.com/harry10086/AirPick/releases"><img alt="Platform" src="https://img.shields.io/badge/platform-Windows%2010%2F11-0078D4.svg"></a>
  <a href="https://www.rust-lang.org/"><img alt="Built with Rust" src="https://img.shields.io/badge/built%20with-Rust-dea584.svg"></a>
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/badge/license-GPL--3.0--only-blue.svg"></a>
</p>

**[核心特性](#核心特性) · [快捷编辑与图形编辑器](#快捷编辑与图形编辑器) · [默认快捷键](#默认快捷键) · [从源码构建](#从源码构建) · [开源许可与致谢](#开源许可与致谢)**

</div>

---
![AirPick_fast](https://github.mianao.info/https://raw.githubusercontent.com/harry10086/picx-images-hosting/master/airpick/AirPick_fast.webp)

---
![AirPick](https://github.mianao.info/https://raw.githubusercontent.com/harry10086/picx-images-hosting/master/airpick/AirPick.webp)

---
## 核心特性

- **极致轻量，纯 CPU 渲染**：不依赖 Electron、WebView2、.NET 或独立显卡，绿色单文件即开即用，迷你主机 / 核显 / 虚拟机 / 远程桌面均流畅运行。
- **常驻零负担**：事件驱动架构，待机 0% CPU，不截图、不打开编辑器时自动释放大位图内存。
- **即刻截屏 + 快捷标注**：支持窗口吸附与控件级捕捉、长截图自动拼接、屏幕贴图（置顶对照 / 缩放 / 二次编辑）。
- **多标签独立图形编辑器**：Chrome 风格无标题栏多标签页、撤销/重做历史、拖拽导入图片、支持截屏后直接进入编辑器（或后台最小化自动收集截图）。
- **四语原生界面**：支持简体中文、繁體中文、English、日本語，以及跟随系统的浅色/深色主题与高 DPI 自适应缩放。

---

## 快捷编辑与图形编辑器

| 类别 | 功能亮点 |
| :--- | :--- |
| **矢量标注** | 矩形（直角 / 圆角）、椭圆、直线、曲线箭头（实心 / 内弧燕尾 / 镂空 × 单向 / 双向 / 圆点）、手绘、荧光笔、线型（实线 / 虚线 / 点划线）、实心填充 |
| **文本与印章** | 横排 / 竖排文字、系统全量字体选择、粗体 / 斜体、闪烁光标、IME 候选框精准跟随；11 款矢量印章（自动编号 / ✓ / ✕ / ? / ! / i / + / − / ♥ / ★ / ↖）与反色模式 |
| **隐私与聚焦** | 高斯模糊 / 方块马赛克二合一（强度可调）、聚光灯（矩形 / 圆形 + 对比度可调）、文字/图片水印（单个 / 平铺 / 原地改文字） |
| **图像与效果** | 边框拖拽裁剪 & 自由裁剪、旋转 / 翻转、自定义比例或宽高缩放、自定义像素扩边、美化边框（6 套渐变背景）、可调圆角裁切、灰度 / 反色 / 锐化 / 提亮 |
| **颜色与辅助** | 快捷色板 + OKLCH 渐变色（双击切换配色）+ 系统原生调色板 + 屏幕取色器 + 贴纸/子图插入 |
| **输出方式** | 复制到剪贴板、保存 / 另存为（PNG / JPG / WebP）、快速保存路径模板、屏幕贴图 |

---

## 默认快捷键

| 快捷键 | 作用 |
| :--- | :--- |
| `F1` | 截屏后快捷编辑 |
| `F2` | 截屏后图片进入编辑器 |
| `F3` | 剪贴板图片贴图到屏幕 / 选区内直接贴图 |
| `E` | 将当前截屏选区（含贴图编辑）送入独立图形编辑器 |
| `Enter` / `Ctrl+C` | 复制并完成 |
| `Ctrl+S` / `Alt+S` | 另存为 / 按模板快速保存 |
| `Ctrl+Z` / `Ctrl+Y` | 撤销 / 重做 |
| `Esc` | 取消 / 退出当前操作 |

> 全部热键与工具栏元素显隐均可在托盘右键「设置」或编辑器左上角菜单「设置」中自定义。

---

## 从源码构建

环境要求：Windows 10/11 + Rust 工具链（MSVC）。

```powershell
git clone https://github.com/harry10086/AirPick.git
cd AirPick
cargo build --release
```

构建产物位于 `target\release\airsnip.exe`。

运行单元测试：

```powershell
cargo test
```

---

## 开源许可与致谢

- 本项目基于 [AirSnip（轻截）](https://github.com/bd-dxg/airsnip) 进行二次开发与功能扩展，感谢原作者的优秀架构与轻量实现。
- 本项目遵循 **[GPL-3.0-only](LICENSE)** 开源协议发布。
