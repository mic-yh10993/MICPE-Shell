# shell-core — MICPE-Shell C++ 外壳核心

本目录是 MICPE-Shell 换芯轮引入的 C++ 外壳核心：桌面（Progman）、任务栏（Shell_TrayWnd）、
开始菜单、托盘、文件窗口与右键菜单宿主。核心产物为 `MICPE-Shell.exe`，运行时读取同目录
`MICPEShellthemes.mic`，并按同目录相对路径拉起 Rust 插件组件（见下文「组件接线约定」）。

## 出处

源码复制自 WinXShell 项目的 PExplorer 仓库（`https://github.com/slorelee/PExplorer.git`，
本地探查 HEAD `5f8b886f326e706e6e4bba0e0b15da7da344857e`，2018-08-19，
`add miss functions for shell part`），即 slorelee 维护的 WinXShell 核心分支
（WinXShell_shellpart 血统）。

PExplorer 的主体源自 ReactOS Explorer 项目（原作者 Martin Fuchs 等，2003–2006 年），
经 WinXShell 项目持续维护与扩展（文件对话框魔改文件窗口、jcfg 配置系统等为 WinXShell 新增）。

## 许可证

MICPE-Shell 整体以 **GPL-3.0-or-later** 分发（仓库根目录 `LICENSE` 为 GPL-3.0 全文）。
本目录各部分的许可构成如下：

- **PExplorer 复制部分（主体）**：原始许可为 **LGPL-2.1-or-later**
  （各文件头声明：Copyright Martin Fuchs 等，"either version 2.1 of the License,
  or (at your option) any later version"）。依据 LGPL 第 3 条（允许将 LGPL 代码
  转换为 GPL）与「or later」条款，本项目将这部分代码以 GPL-3.0-or-later 分发。
  复制文件**原样保留** LGPL-2.1-or-later 版权头，一字未改版权行；被本项目修改过的文件
  在原头下方另加一行修改注记（`Modified for MICPE-Shell, distributed under
  GPL-3.0-or-later.`），原声明不删不改。
- **SuperEasyJSON**（`vendor/json.cpp`、`vendor/json.h`）：MIT 许可
  （Copyright (c) 2013 Jeff Weinstein），全文见 `vendor/LICENSE`，随源码一并保留。
- **无版权头文件**：`jconfig/jcfg.cpp`、`jconfig/jcfg.h`、`shell/fileexplorer.cpp`、
  `shell/fileexplorer.h`、`resource.h` 在上游无单独版权头。`jcfg.*` 与 `fileexplorer.*`
  为 WinXShell 项目文件（slorelee 新增），随上游仓库整体分发、未单独声明许可，
  本项目按仓库整体 LGPL-2.1-or-later 归入并在此标注出处；`resource.h` 为 VS 生成的
  资源 ID 头，无版权内容。
- **资源文件**（`res/*.ico`、`res/*.bmp`）：上游未在仓内声明图标许可
  （历史记录提及部分图标源自 Everaldo 图标集）。本轮保留上游图标文件以保证构建完整；
  仓库 `assets/` 现有资产为 `logo.svg` 与 `th.jpg`，无可直接替换的 `.ico`，
  图标替换留待后续轮次（见回执未验项）。许可待确认状态在此明示。
- **本项目新写代码**：文件头标注 `SPDX-License-Identifier: GPL-3.0-or-later`。

## 裁剪清单（最小子集）

依据探查报告（`micpe-shell-winxshell-swap/report-pexplorer.md` §8.2）入仓。

### 保留

| 路径 | 说明 |
|---|---|
| `explorer.cpp/.h`、`precomp.h/.cpp`、`globals.h`、`externals.h`、`resource.h` | 入口、全局、图标缓存、文件类型 |
| `explorer_intres.rc`、`explorer-zh.rc`、`explorer-en.rc` | 中性资源 + 中文（主）/英文（回退）本地化 |
| `WinXShell.exe.manifest` | Common-Controls 6.0 依赖声明（manifest 单通道，见工程说明） |
| `MICPEShellthemes.mic` | 运行时配置（已按 MICPE 改写，文件名保持不变） |
| `MICPE-Shell.vcxproj` | 工程（由 WinXShell_VS2015.vcxproj 迁移：v143 + Win10 SDK，TargetName=MICPE-Shell） |
| `desktop/desktop.cpp/.h` | 桌面（Progman + 系统 shell view 宿主） |
| `taskbar/desktopbar.cpp/.h` | Shell_TrayWnd 容器 |
| `taskbar/taskbar.cpp/.h` | 运行窗口按钮条 |
| `taskbar/traynotify.cpp/.h` | 托盘 + 时钟 |
| `taskbar/startmenu.cpp/.h` | 开始菜单 |
| `taskbar/quicklaunch.cpp/.h` | 快速启动栏 |
| `shell/fileexplorer.cpp/.h` | 文件窗口（IFileOpenDialog 路线） |
| `shell/entries.cpp/.h`、`shell/shellfs.cpp/.h`、`shell/winfs.cpp/.h` | 条目/PIDL 模型 |
| `utility/window.cpp/.h`、`utility/utility.cpp/.h`、`utility/shellclasses.cpp/.h`、`utility/shellbrowserimpl.cpp/.h` | 窗口框架、基础工具、COM/shell 包装、桌面宿主 |
| `dialogs/settings.cpp/.h` | 设置属性表（保留原样作降级入口，主设置入口已接线至 MICPE-Settings.exe） |
| `services/shellservices.cpp/.h` | SSO 线程 |
| `services/startup.c` | 启动项处理（保留文件，默认不处理，见启动适配） |
| `jconfig/jcfg.cpp/.h` | jcfg 配置系统 |
| `vendor/json.cpp/.h` + `vendor/LICENSE` | SuperEasyJSON（MIT） |
| `res/` 下 rc 引用的全部 `.ico/.bmp`（62 个） | 图标/位图资源 |
| `micpe/micpe_components.cpp/.h` | 本项目新增：组件拉起、首运行种子、配置重载、SAS 尽力捕获（GPL-3.0-or-later） |
| `micpe/draw.cpp/.h` | 本项目新增：共享 GDI 绘制辅助——抗锯齿圆角矩形/描边/线段/头像（缓存的 AlphaBlend 角块，不依赖 GDI+）与 `MicpeBlendColor`（GPL-3.0-or-later） |

### 丢弃（未复制）

| 上游路径 | 理由 |
|---|---|
| `notifyhook/` | 独立钩子 DLL，未被主构建使用；`traynotify.cpp/.h` 中引用均在 `#ifdef USE_NOTIFYHOOK` 内（未定义），删除无连锁 |
| `taskbar/favorites.cpp/.h` | 未编入 VS2015 构建；连锁：`globals.h` 的 `#include "taskbar/favorites.h"` 已移除（全仓无 Favorites 符号使用） |
| `dialogs/searchprogram.cpp/.h` | 未编入；连锁：`startmenu.cpp` 的 `#include "../dialogs/searchprogram.h"` 已移除（无符号使用） |
| `utility/shelltests.cpp`、`utility/splitpath.c` | 测试/未编入辅助 |
| `explorer-ja.rc` | 不需要日文资源 |
| `explorer.rc` | 未编入的旧入口（版本串已在 intres 内嵌） |
| `explorer-cfg-template.xml` | 废弃 XML 模板，现行代码走 jcfg |
| `StartMenuUI/` | HTML 原型素材，无任何引用 |
| `PExlorer_VS2012.sln/.vcxproj*` | 旧工程，迁移后只留一套 |
| `doc/` | ReactOS 时代历史文档，不进构建 |
| `res/logov.psd` | logo 源图，构建不需要 |

## 构建

- 工程：`MICPE-Shell.vcxproj`（单工程，直接 msbuild 构建，不配 .sln——单工程无解决方案级
  配置需求，CI 以 `msbuild MICPE-Shell.vcxproj /p:Configuration=Release /p:Platform=x64`
  构建最简单可靠；输出目录由工程内 `$(MSBuildProjectDirectory)` 相对路径给出）。
- 工具集：PlatformToolset `v143`，WindowsTargetPlatformVersion `10.0`。
- 主配置：`Release|x64`；保留 `/MT` 静态 CRT、Unicode、`_WIN32_WINNT=0x0601`。
- 产物名：`MICPE-Shell.exe`（TargetName）。
- Manifest：只保留 `explorer_intres.rc` 内的 `RT_MANIFEST` 嵌入一条通道；
  工程 `AdditionalManifestFiles` 已清空，避免双通道重复嵌入冲突。
- dwmapi：`DwmGetWindowAttribute` 已改为 LoadLibrary/GetProcAddress 动态取址，
  不再链接 Dwmapi.lib（PE 在 DWM-off 时 System32\dwmapi.dll 不保证在位）。

## 组件接线约定（与 Rust 插件侧对齐，勿单方更改）

安装目录 = `MICPE-Shell.exe` 同目录。核心按同目录路径拉起以下组件 exe：

| 组件 | 文件名 | 拉起方式与参数 |
|---|---|---|
| 任务管理器 | `MICPE-TaskMgr.exe` | 无参数。入口：任务栏右键「任务管理器」、开始菜单「任务管理器」项、Ctrl+Shift+Esc 热键、Ctrl+Alt+Del 尽力捕获 |
| 设置 | `MICPE-Settings.exe` | 无参数 = 打开设置首页。页面参数：`--page personalization`（个性化，桌面背景右键入口）、`--page taskbar`（任务栏，任务栏右键入口预留）、`--page startmenu`（开始菜单预留）、`--page display`、`--page sound`、`--page network`、`--page accessibility`。未知页面参数由设置侧回退首页 |
| 快速设置 / 搜索 | `MICPE-Panels.exe` | `--quick` = 快速设置面板（托盘时钟点击）；`--search` = 搜索面板（开始菜单「搜索」项） |
| 压缩/ISO 助手 | `MICPE-Archive.exe` | 动词参数：`extract-here "<path>"`、`extract-to "<path>"`、`compress "<path>"`、`mount-iso "<path>"`、`open-iso "<path>"`（右键菜单动词，见首运行种子） |
| 照片查看器 | 沿用 Rust 侧现有名字 | 由文件关联拉起，核心不直接调用 |

### 配置重载

核心注册窗口消息名 **`MICPE_ShellReloadConfig`**（`RegisterWindowMessage`）。
设置侧写完 `MICPEShellthemes.mic` 后向桌面窗口（Progman）发送该消息
（`SendMessage(HWND_BROADCAST, msg, 0, 0)` 亦可，核心在桌面窗口与任务栏窗口均处理）。
核心收到后重读 jcfg 并应用：重绘任务栏与桌面背景、按新高度调整任务栏位置与工作区。
任务栏高度的 jcfg 静态缓存（`JCfg_GetDesktopBarHeight`）在重载时一并刷新。

### 设置页面参数约定（核心 → MICPE-Settings.exe）

- 桌面背景右键「个性化」→ `MICPE-Settings.exe --page personalization`
- 任务栏右键「任务栏设置」→ `MICPE-Settings.exe --page taskbar`
- 开始菜单「设置」→ `MICPE-Settings.exe`（无参数，首页）

## 首运行种子（核心启动时、幂等、失败不阻塞）

核心在桌面模式启动后执行一次种子（`micpe/micpe_components.cpp` 的 `MicpeSeedFirstRun`）：

1. **开始菜单快捷方式**（双写两层，已存在不覆盖）：根菜单枚举
   `CSIDL_STARTMENU` 并在顶层显示其条目，`CSIDL_PROGRAMS` 条目只出现在
   「程序」子菜单里，因此同一批快捷方式同时种到两层（根层保证打开
   开始菜单第一眼可见，Programs 层保持标准位置）。清单：设置、
   任务管理器（同目录组件 exe）、此电脑（`::{20D04FE0-3AEA-1069-A2D8-08002B30309D}`）、
   文件资源管理器（核心自身路径）、记事本、命令提示符、注册表编辑器、
   画图、Windows PowerShell。每个目标先做存在性检查（`%SystemRoot%\System32`
   等路径，记事本/注册表编辑器另查 `%SystemRoot%` 根目录），映像里缺失的
   工具直接跳过、不留死链。种子在任务栏创建之前执行，且根菜单每次打开
   时重扫（`StartMenuRoot::RefreshEntries`），首启即可见、之后新增的
   快捷方式下次打开即出现。
2. **桌面「此电脑」兜底**：检查 HKLM/HKCU
   `Software\Microsoft\Windows\CurrentVersion\Explorer\Desktop\NameSpace`
   是否含此电脑 CLSID 子键，缺失时在桌面目录（`CSIDL_DESKTOPDIRECTORY`）放
   「此电脑」快捷方式。
3. **压缩/ISO 右键动词**（只写 HKCU，幂等）：
   - `.7z/.zip/.rar/.tar/.gz/.bz2/.xz/.cab`：`解压到此处`→`extract-here`、
     `解压到文件夹`→`extract-to`（经 ProgID 与扩展名双写，见实现注释）；
   - 文件夹（`Directory` 与 `Directory\Background`）：`压缩为 7z`→`compress`；
   - `.iso`：`挂载`→`mount-iso`、`打开`→`open-iso`。
   动词命令均指向同目录 `MICPE-Archive.exe`。

## 启动适配

- `services/startup.c` 保留，但启动项处理**默认关闭**（等价 `-noautostart` 默认开）；
  仅命令行显式 `-autostart` 时才处理启动项（PE 启动链归 builder/PECMD，避免重复执行）。
- `-winpe` 的 `ChangeUserProfileEnv` 加守卫：`USERPROFILE` 目录已存在且可写时
  不改写环境（builder 已修用户环境，核心不与之打架）；仅当目录不存在或不可写时
  才走原改写逻辑（写死 X: 路径的原逻辑保留为兜底）。

## 热键与 SAS 说明

- `Ctrl+Shift+Esc`：`RegisterHotKey` 注册，拉起 `MICPE-TaskMgr.exe`。
- `Ctrl+Alt+Del`：`WH_KEYBOARD_LL` 低级键盘钩子尽力捕获，拉起任务管理器。
  **这不是真 SAS**：Winlogon 的 SAS 在更低层处理，钩子只能在 SAS 未被系统吞掉的
  场景下生效（与现行 Rust 版同等强度）。真 SAS 需 Winlogon 侧方案，不在本核心范围。
