# MICPE-Shell

为 MICPE（WinPE）定制的 Win11 风外壳，基于开源项目 [WinRust](https://github.com/Lemxy/WinRust) v0.8.0 定制。WinRust 采用 MIT OR Apache-2.0 双许可，本仓库保留上游署名与两份许可文件（LICENSE-MIT、LICENSE-APACHE），修改部分同样以双许可发布。

在 PE 里完全取代 explorer.exe 外壳：任务栏、开始菜单、桌面、文件管理器（含“此电脑”）、设置、任务管理器。

v0.3.0 架构：单组件 + dll——主程序 MICPE-Shell.exe 单进程多线程承载桌面、任务栏、开始菜单、托盘、文件窗口、设置、任务管理器、照片查看、运行框、搜索、快速设置与热键，MICPE-ShellHook.dll 只做跨进程窗口创建/销毁钩子通知（缺失时任务栏轮询兜底）；桌面自接管渲染（Progman + WorkerW 兼容层），不托管系统 IShellView、不靠系统图像列表，核心启动只依赖 kernel32/user32/gdi32/advapi32 与 Rust 运行时，面向极度精简的 PE 映像。

## 定制内容

- SYSTEM 会话适配：默认浅色主题 + 中文 + Win11 蓝强调色烘焙进代码；配置目录不可写时回退 exe 同目录；不依赖 PE 里不存在的服务与用户配置文件；关机/重启走 wpeutil。explorer.exe/taskmgr.exe 硬链接指向主 exe，主程序按 argv0 分发到文件窗口/任务管理器，也可 `--component` 单独运行某组件。
- 极简 PE 依赖：dwmapi/gdiplus/wlanapi 动态加载，WiFi/蓝牙/音量/显示动态探测、无服务时隐藏或禁用不报错；核心图标自绘字形兜底，系统图标资源只作可选增强并做空白检测。逐项依赖清单与 WinXShell 功能对照见说明文档。
- Win11 化：圆角、半透明（DWM 材质优先，无 DWM 时分层窗口回退）、统一设置（深浅色、8 个 Win11 强调色预设 + 自定义色、任务栏、开始菜单、文件管理器查看方式同一入口）、开始菜单固定项网格 + 字母序全部应用列表 + 电源二级菜单、快速设置只留 WiFi/蓝牙/辅助功能/音量。
- 文件管理器：单窗口导航（无多标签页）、“此电脑”根视图、回收站统一为特殊文件夹视图（还原/彻底删除/清空）、查看模式（大/中/小图标、列表、详细信息）、精简右键菜单。
- Ctrl+Alt+Del（钩子捕获后）与 Ctrl+Shift+Esc 直接打开自实现任务管理器；关机/重启在开始菜单电源二级菜单。
- 精简：删除安装程序与自动更新、模组商店与索引搜索、chrome-rs、debloat、purge、wiztree、rs-du、Windows Update 页；自研 ZIP 引擎删除，压缩/解压改调用外部 7-Zip，ISO 挂载走 ImDisk（均由 PE 映像提供，探测不到时菜单隐藏）。
- 照片查看器：Win11 照片应用式界面（命令栏、胶片条、缩放/旋转/删除/全屏），WIC 解码，文件管理器双击图片默认用它打开。

## 构建

GitHub Actions（windows-latest）构建：`cargo build --release`，产物 zip 含 `MICPE-Shell.exe`、`MICPE-ShellHook.dll`、`PECMD.ini`、`startnet.cmd` 与说明文档。打 `v*` tag 时自动发 Release。

## 集成

见 [packaging/说明文档.md](packaging/说明文档.md)：exe 与 dll 放 `X:\Windows\System32\MICPE\MICPE-Shell\`，外壳在 SYSTEM 会话里由 PECMD 以 SHEL 拉起主 exe（主方案，startnet 备选），不设置 Winlogon Shell，启动不依赖注册表。依赖清单（加载期必需/运行时可选）、WinXShell 功能对照与全部配置文件格式都在说明文档里。

## 上游

- WinRust：https://github.com/Lemxy/WinRust（v0.8.0，提交 6522451）
- 本仓库复刻 WinXShell 的 PE 外壳功能与逻辑（任务栏/托盘/桌面/关机对话框等），全部自写实现、UI 按 Win11 重做，未复制其代码。WinXShell 外壳源码为 slorelee/PExplorer 的 WinXShell_shellpart 分支（基于 ROS Explorer，LGPL-2.1）；逐项对照与差异（不加载 SSO、不支持第三方开始菜单绑定等）见说明文档。
