# MICPE-Shell

为 MICPE（WinPE）定制的 Win11 风外壳，基于开源项目 [WinRust](https://github.com/Lemxy/WinRust) v0.8.0 定制。WinRust 采用 MIT OR Apache-2.0 双许可，本仓库保留上游署名与两份许可文件（LICENSE-MIT、LICENSE-APACHE），修改部分同样以双许可发布。

在 PE 里完全取代 explorer.exe 外壳：任务栏、开始菜单、桌面、文件管理器（含“此电脑”）、设置、任务管理器、安全选项（SAS）。

## 定制内容

- SYSTEM 会话适配：默认浅色主题 + 中文 + Win11 蓝强调色烘焙进代码；配置目录不可写时回退 exe 同目录；不依赖 PE 里不存在的服务与用户配置文件；关机/重启走 wpeutil。
- Win11 化：圆角、半透明（DWM 材质优先，无 DWM 时分层窗口回退）、统一设置（深浅色、8 个 Win11 强调色预设 + 自定义色、任务栏、开始菜单、文件管理器查看方式同一入口）、开始菜单固定项网格 + 字母序全部应用列表 + 电源二级菜单、快速设置只留 WiFi/蓝牙/辅助功能/音量。
- 文件管理器：单窗口导航（无多标签页）、“此电脑”根视图、回收站统一为特殊文件夹视图（还原/彻底删除/清空）、查看模式（大/中/小图标、列表、详细信息）、精简右键菜单。
- SAS 自实现：Ctrl+Alt+Del 安全选项（任务管理器、重启外壳代替注销、重启、关机），含 Ctrl+Shift+Esc 等等价入口。
- 精简：删除安装程序与自动更新、模组商店与索引搜索、chrome-rs、debloat、purge、wiztree、rs-du、Windows Update 页；自研 ZIP 引擎删除，压缩/解压改调用外部 7-Zip，ISO 挂载走 ImDisk（均由 PE 映像提供，探测不到时菜单隐藏）。
- 照片查看器：Win11 照片应用式界面（命令栏、胶片条、缩放/旋转/删除/全屏），WIC 解码，文件管理器双击图片默认用它打开。

## 构建

GitHub Actions（windows-latest）构建：`cargo build --release`，产物 zip 含全部 exe、`PECMD.ini`、`startnet.cmd` 与说明文档。打 `v*` tag 时自动发 Release。

## 集成

见 [packaging/说明文档.md](packaging/说明文档.md)：exe 放 `X:\Windows\System32\MICPE\MICPE-Shell\`，外壳在 SYSTEM 会话里由 PECMD 拉起（主方案，startnet 备选），不设置 Winlogon Shell，启动不依赖注册表。

## 上游

- WinRust：https://github.com/Lemxy/WinRust（v0.8.0，提交 6522451）
- 本仓库的定制思路参考了 WinXShell 的 PE 外壳行为（任务栏/托盘/桌面/SAS/关机对话框的逻辑），UI 全部按 Win11 重做，未复制其代码。
