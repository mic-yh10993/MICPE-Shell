# MICPE-Shell

为 x64 WinPE 提供轻量的桌面、任务栏、开始菜单和文件管理。界面使用 Win32、GDI 和现有系统控件，不需要 UWP、WinUI 3、Windows App SDK 或 .NET 桌面运行时。兼容性取决于映像提供的系统 DLL、COM 注册、字体和 Shell 命名空间。

## 结构

- `MICPE-Shell.exe` 是常驻核心，托管桌面、任务栏、通知区、开始菜单、搜索和热键；不另外启动桌面或任务栏进程。
- `MICPE-Explorer.exe` 是唯一文件窗口。外层自绘，内容使用系统 `IShellView`。入口新开窗口，窗口内双击文件夹同窗导航，Ctrl+单击导航项或中键显式新开。回收站和此电脑走系统命名空间。启动失败记录在 `%TEMP%\micpe-open.log`，不切换另一套宿主。
- 设置、任务管理器、快速设置和压缩助手按需独立启动。图片使用映像文件关联；压缩和挂载另需 7-Zip、ImDisk。
- `MICPEShellthemes.mic` 统一控制主题。默认中文、浅色，可切换深色和强调色。`fluent_data.bin` 是同一构建共用的图标掩码，不能拆散或混版。

## 构建与接入

GitHub Actions 使用 Windows x64 Release 构建，运行单元测试、直接导入审计、品牌与图标来源检查、截图和交互验收。下载 `MICPE-Shell` 制品后，解开其中的发布 ZIP；不要把外层制品包直接放进映像。截图与验证日志在 `MICPE-Shell-screenshots` 制品中。

将包内文件按原目录结构放入 `%WinDir%\System32\MICPE\MICPE-Shell`。在 PE 启动配置中合并 PECMD 或 startnet 片段，二选一。不要覆盖现有系统文件。见[集成与排障说明](packaging/说明文档.md)（成品包内为同级 `说明文档.md`）及包内 `imports.md`。先在可回滚的 PE 映像实测，再替换已有外壳；普通 Windows 的截图通过不等于 PE 已验证。

## 许可与来源

本项目整体按 GPL-3.0-or-later 分发，见 `LICENSE`。C++ 核心基于 ReactOS Explorer（Martin Fuchs 等，经 slorelee 的分支），原始许可 LGPL-2.1-or-later，保留源文件声明，按 LGPL 第 3 条与后续版本条款纳入本项目。核心内含 SuperEasyJSON（Jeff Weinstein，MIT，见 `shell-core/vendor/LICENSE`，成品包为 `LICENSES/SuperEasyJSON-MIT.txt`）。Rust 组件基于 Lemxy 的 v0.8.0（6522451），保留 MIT OR Apache-2.0 声明，见 `LICENSE-MIT`、`LICENSE-APACHE`。原始项目路径和逐文件归属保留在源代码与源码说明中。

部分图标来自 Microsoft Fluent UI System Icons（Copyright (c) 2020 Microsoft Corporation，MIT），经改色、光栅化与徽标合成；许可见包内 `LICENSES/Fluent-Icons-MIT.txt`，逐文件出处见源码 `third_party/fluentui-system-icons/PROVENANCE.json`。导航分组等设计参考 Mingcodeingmiao/rust-explorer（Apache-2.0），未复制代码。v0.4.0 及更早版本对已有接收者的许可不变。
