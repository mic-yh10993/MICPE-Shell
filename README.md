# MICPE-Shell

为 MICPE（WinPE）定制的 Win11 风外壳。外壳核心（桌面、任务栏、开始菜单、托盘、文件窗口、右键菜单）采用开源项目 WinXShell（PExplorer，基于 ReactOS Explorer）的源码；设置、任务管理器、照片查看器、快速设置与搜索面板、压缩助手等组件源自 [WinRust](https://github.com/Lemxy/WinRust) v0.8.0 定制。本项目整体以 GPL-3.0-or-later 发布，许可构成见文末「许可」一节。

在 PE 里完全取代 explorer.exe 外壳：任务栏、开始菜单、桌面、文件管理器（含“此电脑”）、设置、任务管理器。

v0.5.0 架构：C++ 外壳核心 + Rust 组件 exe 群——主程序 MICPE-Shell.exe（PExplorer 源码，单进程托管 Progman 桌面、Shell_TrayWnd 任务栏/托盘、开始菜单、文件窗口与右键菜单，走系统 shell 命名空间与 IShellView）；设置、任务管理器、照片查看器、快速设置与搜索面板、压缩助手为独立组件 exe，由核心按路径拉起。桌面图标由系统 shell view 绘制，文件窗口为系统文件对话框宿主，面向 MICPE 的 PE 映像（依赖面见说明文档逐项清单）。

## 定制内容

- SYSTEM 会话适配：默认浅色主题 + 中文 + Win11 蓝强调色烘焙进代码；配置目录不可写时回退 exe 同目录；不依赖 PE 里不存在的服务与用户配置文件；关机/重启走 wpeutil。explorer.exe/taskmgr.exe 硬链接指向主 exe，主程序按 argv0 分发到文件窗口/任务管理器，也可 `--component` 单独运行某组件。
- 极简 PE 依赖：dwmapi/gdiplus/wlanapi 动态加载，WiFi/蓝牙/音量/显示动态探测、无服务时隐藏或禁用不报错；核心图标自绘字形兜底，系统图标资源只作可选增强并做空白检测。逐项依赖清单与 WinXShell 功能对照见说明文档。
- Win11 化：圆角、半透明（DWM 材质优先，无 DWM 时分层窗口回退）、统一设置（深浅色、8 个 Win11 强调色预设 + 自定义色、任务栏、开始菜单、文件管理器查看方式同一入口）、开始菜单固定项网格 + 字母序全部应用列表 + 电源二级菜单、快速设置只留 WiFi/蓝牙/辅助功能/音量。
- 文件管理器：单窗口导航（无多标签页）、“此电脑”根视图、回收站统一为特殊文件夹视图（还原/彻底删除/清空）、查看模式（大/中/小图标、列表、详细信息）、精简右键菜单。
- Ctrl+Alt+Del（钩子捕获后）与 Ctrl+Shift+Esc 直接打开自实现任务管理器；关机/重启在开始菜单电源二级菜单。
- 精简：删除安装程序与自动更新、模组商店与索引搜索、chrome-rs、debloat、purge、wiztree、rs-du、Windows Update 页；自研 ZIP 引擎删除，压缩/解压改调用外部 7-Zip，ISO 挂载走 ImDisk（均由 PE 映像提供，探测不到时菜单隐藏）。
- 照片查看器：Win11 照片应用式界面（命令栏、胶片条、缩放/旋转/删除/全屏），WIC 解码，文件管理器双击图片默认用它打开。

## 构建

GitHub Actions（windows-latest）构建：外壳核心用 MSBuild 编译 shell-core/ 的 VS 工程（x64 Release），Rust 组件用 `cargo build --release`；产物 zip 含 `MICPE-Shell.exe`、核心配置、组件 exe、`PECMD.ini`、`startnet.cmd`、说明文档与许可文件。打 `v*` tag 时自动发 Release。

## 集成

见 [packaging/说明文档.md](packaging/说明文档.md)：exe 与 dll 放 `X:\Windows\System32\MICPE\MICPE-Shell\`，外壳在 SYSTEM 会话里由 PECMD 以 SHEL 拉起主 exe（主方案，startnet 备选），不设置 Winlogon Shell，启动不依赖注册表。依赖清单（加载期必需/运行时可选）、WinXShell 功能对照与全部配置文件格式都在说明文档里。

## 上游

- WinRust：https://github.com/Lemxy/WinRust（v0.8.0，提交 6522451）
- WinXShell / PExplorer：外壳核心源码，源自 ReactOS Explorer（Martin Fuchs 等），经 slorelee 的 WinXShell_shellpart 分支。v0.5.0 起直接采用其源码（shell-core/），不再自写实现；与 MICPE 的差异（不加载 SSO、不支持第三方开始菜单绑定等）见说明文档。

## 许可

本项目整体以 **GPL-3.0-or-later** 发布，许可证全文见根目录 `LICENSE`。构成如下：

- **外壳核心（shell-core/）**：源自 ReactOS Explorer / WinXShell（PExplorer），Copyright Martin Fuchs 等，原始许可为 LGPL-2.1-or-later（各文件保留原有版权头与声明，未删除或改写版权行）。按 LGPL 第 3 条与“or later”条款，该部分在本项目中以 GPL-3.0-or-later 分发。核心内含的 SuperEasyJSON（vendor/）为 MIT 许可，声明见 `shell-core/vendor/LICENSE`。
- **Rust 组件（plugins/、common/ 等）**：源自 WinRust（Lemxy），原始许可为 MIT OR Apache-2.0 双许可，声明文件 `LICENSE-MIT`、`LICENSE-APACHE` 保留在仓库根目录，WinRust 来源文件的署名与声明予以保留；该部分代码随本项目整体以 GPL-3.0-or-later 分发（MIT 与 Apache-2.0 均允许并入 GPL-3.0 作品）。
- **本项目新写代码**：GPL-3.0-or-later，文件头标注 `SPDX-License-Identifier: GPL-3.0-or-later`。
- **图标（Fluent UI System Icons）**：本软件的界面字形图标与文件图标来自 Microsoft Fluent UI System Icons（MIT 许可，Copyright (c) 2020 Microsoft Corporation），经改色、光栅化与徽标合成后使用；MIT 许可全文随包见 `LICENSES/Fluent-Icons-MIT.txt`，逐文件出处与修改记录见仓库 `third_party/fluentui-system-icons/PROVENANCE.json`。该部分按 MIT 分发，不改标为 GPL。
- **历史版本**：v0.4.0 及更早版本对已有接收者仍按 MIT OR Apache-2.0 双许可（已发出的许可不可追溯撤销）；自 v0.5.0 起的新版本走 GPL-3.0-or-later。
