# MICPE-Shell 瘦身审计清单

基线：v0.7.24（origin/main `3849edc`），成品 zip 基线 3,641,578 B。
口径（用户 2027-01-02 拍板）：轻量快捷；原先有但用不着、已有自实现的都移除；
不要臃肿回退链，兼容性不靠回退链保证。
协调：原生经典回退宿主由另一线（`fix/remove-classic-fallback`）移除，本清单不碰那面，
只在「待拍板」里标注与之相邻、需合并时对账的项。

方法：文件字节/行数实测（2027-01-02，worktree `micpe-shell-slim`）；
引用关系用 grep 全仓核实（`.cpp/.h/.rs/.rc/.ps1/.yml/.toml/.ini/.cmd/.md`，
zh.rc 为 UTF-16 单独解码核）；资源 ID 另查数值引用（图标种子表按数值 ID 写注册表）。
「成品影响」指进 `dist/MICPE-Shell.zip` 的部分（6 个 exe + wallpaper.jpg +
MICPEShellthemes.mic + PECMD.ini/startnet.cmd + 说明文档 + LICENSE×3 + Fluent LICENSE + README，
见 `.github/workflows/build.yml` Package 步）；仓库-only 项不影响 zip，只减仓库/编译面。

## 组件总表

| 组件 | 来源 | 文件 | 字节 | 行数 | 成品 | 结论 |
|---|---|---:|---:|---:|---|---|
| shell-core/desktop | PExplorer 底子+自研改 | 2 | 79,532 | 2,271 | core exe | 保留（Progman 桌面托管）；WinXNew 旧键别名见待拍板 |
| shell-core/taskbar | PExplorer 底子+自研 Win11 面 | 10 | 354,085 | 10,841 | core exe | 保留（Shell_TrayWnd/托盘协议）；经典开始菜单/快速启动与另一线相邻，待对账 |
| shell-core/shell | PExplorer 命名空间 | 8 | 111,343 | 3,408 | core exe | 保留（命名空间/PIDL/打开链）；fileexplorer 经典宿主归另一线 |
| shell-core/utility | PExplorer 基础类 | 8 | 188,852 | 6,833 | core exe | 保留；PropSheet 基础设施随旧属性页移除后可再审（待拍板） |
| shell-core/micpe | 自研（Win11 菜单/开始/组件/种子） | 10 | 673,318 | 13,249 | core exe | 保留；fluent_masks.h 294,593 为生成掩码（右键菜单字形），非死代码 |
| shell-core/dialogs | PExplorer 旧属性页 | 2 | 9,940 | 355 | core exe | **第一批移除**：ExplorerPropertySheet 零调用，入口已改拉 Rust 设置 |
| shell-core/services | PExplorer（SSO+autostart） | 3 | 22,018 | 640 | core exe | 待拍板（见下） |
| shell-core/jconfig | WinXShell jcfg 解析 | 2 | 16,457 | 464 | core exe | 保留：MICPEShellthemes.mic 单一主题源的解析器，非旧主题引擎（wxsUI 全仓 0 命中） |
| shell-core/vendor | 第三方 json | 3 | 59,096 | 1,632 | core exe | 保留（jcfg 依赖）；LICENSE 保留 |
| shell-core/res | 图标/位图资源 | 84 | 1,794,695 | — | core exe | 部分第一批移除（零引用资源）；micpe-icons 300–321 为内置兜底+种子，**保留勿删** |
| common | WinRust 底+自研共享库 | 20 | 548,393 | 9,981 | 5 个 Rust exe | eco/mem/wallpaper 三模块零调用，第一批移除；其余保留 |
| plugins/explorer | WinRust 底+自研 Win11 窗口 | 8 | 390,716 | 8,868 | MICPE-Explorer.exe | 保留 |
| plugins/rust-settings | WinRust 底+自研设置 | 16 | 328,972 | 6,015 | MICPE-Settings.exe | 保留；已删更新/商店页（8 页：显示/声音/网络/蓝牙/个性化/任务栏/桌面/关于）；apps 死链第一批移除 |
| plugins/rtaskmgr-win32 | WinRust 底+自研任务管理器 | 22 | 320,731 | 6,203 | MICPE-TaskMgr.exe | 保留；各模块均有调用方（gpu/net/startup/store/suspect 皆被 app/data/draw 引用） |
| plugins/panels | 自研快速设置 | 11 | 82,504 | 1,556 | MICPE-Panels.exe | 保留（状态簇入口）；Cargo 注释提 AppsFolder/Store 激活，代码无 AppsFolder/Appx 命中，注释待清理 |
| plugins/archive | 自研压缩/ISO 助手 | 8 | 25,612 | 403 | MICPE-Archive.exe | 保留：核心种右键动词指向它，调外部 7-Zip/ImDisk，非重复实现 |
| plugins/photoview | WinRust 照片查看器 | 7 | 52,104 | 691 | 不进成品 | **第一批移除**：v0.7.8 起不在 workspace、未构建，图片改旧版 Windows 照片查看器 |
| third_party/fluentui-system-icons | Fluent 图标源（MIT） | 670 | 1,032,242 | — | 仅 LICENSE 进包 | 保留：668 个 SVG 与 PROVENANCE.json 一一对应（CI 来源门逐个验哈希），是生成 fluent_data.bin/fluent_masks.h/ICO 的源；删源即断可复现生成 |
| packaging | 自研打包 | 4 | 403,929 | 211 | wallpaper 355,794+文档进包 | 保留（雪山壁纸为用户定版）；壁纸再压缩见待拍板 |
| tools | 自研生成脚本 | 3 | 112,874 | 1,097 | 不进成品 | gen-*.py 保留；`__pycache__/*.pyc` 63,271 为误提交字节码，第一批移除+gitignore |
| assets | 旧资产 | 2 | 22,573 | — | 不进成品 | **第一批移除**：logo.svg/th.jpg 全仓零引用（仅 shell-core/README 一句提及，同步改） |
| .github | CI | 2 | 283,467 | 4,779 | — | 保留；screenshots.ps1 268,208 为截图门本体，非臃肿 |

## 第一批移除（低风险、确证无引用/已有替代）

### A. 仓库-only（zip 不变，减仓库与编译面）
1. `plugins/photoview/` 整目录（52,104 B）：不在 Cargo workspace、不构建、不进包；
   替代为映像集成的旧版 Windows 照片查看器（v0.7.8 已定版）。同步删根 Cargo.toml
   的 photoview 注释块、rust-settings Cargo.toml 里 photoview 注释半句。
   `common::host::Comp::PhotoView` 枚举值保留（host 整体处置见待拍板，避免半改）。
2. `tools/__pycache__/gen-fluent-icons.cpython-312.pyc`（63,271 B）：误提交字节码；
   `.gitignore` 加 `__pycache__/`。
3. `assets/logo.svg`+`assets/th.jpg`（22,573 B）：零引用；同步改 shell-core/README 提及句。
4. `common/src/eco.rs`（6,959 B，游戏模式 EcoQoS 循环）：`game_on/auto_loop` 全仓零调用
   （原 topbar 组件已不存在）。删模块+lib.rs `pub mod eco;`。
5. `common/src/mem.rs`（5,617 B，standby purge）：`lists/purge_standby/total_ram` 等零调用。
   删模块+`pub mod mem;`。
6. `common/src/wallpaper.rs`（4,339 B，壁纸转 BMP）：`stamp/bmp` 零调用（桌面由核心托管，
   壁纸走 themes.mic）。删模块+`pub mod wallpaper;`。
   注：4–6 为 pub 模块，链接器本已死代码消除，zip 影响≈0；收益在编译面与误读面。

### B. 核心 exe 内（直接减成品）
7. `shell-core/dialogs/settings.cpp/.h`（9,940 B）：PExplorer 旧属性页
   （桌面/任务栏/开始菜单三页+MdiSdiDlg）。`ExplorerPropertySheet` 全仓只有声明+定义、
   零调用；两处入口（desktopbar/startmenu 的 ID_DESKTOPBAR_SETTINGS）已改
   `MicpeLaunchSettings` 拉 Rust 设置（统一设置定版）。连带删：
   - vcxproj 的 ClCompile/ClInclude 两项；desktopbar.cpp/startmenu.cpp 的
     `#include "../dialogs/settings.h"`（两文件不用其任何符号，grep 核实）；
     explorer.cpp 里注释掉的 include 行。
   - 对话框资源 IDD_DESKBAR_DESKTOP/TASKBAR/STARTMENU、IDD_MDI_SDI（en+zh 两份 .rc
     的 DIALOGEX 块、DESIGNINFO 条目、AFX_DIALOG_LAYOUT 块）。
   - 仅被该页用的位图 IDB_ICON_ALIGN_0..10（11×3,718=40,898 B 源文件）及
     IDB_MDI/IDB_SDI（仅 MDI/SDI 对话框控件引用）。
8. 零引用嵌入资源（代码/数值/注册表种子三路皆无引用）：
   - IDI_APPICON `res/appicon.ico`（44,993 B）：唯一引用是 explorer.cpp 注释掉的一行。
   - IDB_DRIVEBAR `res/drivebar.bmp`（4,086）、IDB_IMAGES `res/images.bmp`（1,262）、
     IDB_TOOLBAR `res/toolbar.bmp`（4,918）、IDB_TB_SH_DEF_16 `res/tbshdef.bmp`（280，
     仅两处注释引用）。
   同步删 explorer_intres.rc 条目、vcxproj Image 项、resource.h 对应 define
   （IDB_TB_SH_DEF_16 与 IDI_COMPUTER 同为 101、IDB_TOOLBAR 与 IDI_EMPTY 同为 103，
   删 define 不影响保留项）。
9. 重复图标资源 IDI_WINXSHELL_BIG：`res/micpe-big.ico` 与 `res/micpe.ico` 内容哈希相同
   （各 44,512 B），exe 内嵌两份。唯一调用点 explorer.cpp 关于框 Paint 改用
   IDI_WINXSHELL（同图），删 BIG 资源条目+文件+define。画面不变。

### C. Rust 设置 exe 内
10. 设置「已装程序/卸载」死链：`apps_rows`（lib.rs）零调用 → `ext::programs/App/uninstall`
    仅被它与一个 #[ignore] live 测试引用；`Cmd::Uninstall` 仅在 apps_rows 构造、
    两处 match 臂处理。整链删除（PE 无卸载场景，设置 8 页本无此页）。
    同步改 lib.rs 头注释里过时的「Apps/Windows Update」页目描述。

### 保留不动（本批明确排除）
- 许可证文件头、LICENSE/LICENSE-MIT/LICENSE-APACHE、README 许可章节、vendor/LICENSE、
  Fluent LICENSE+PROVENANCE。
- 内置图标兜底：micpe-icons 300–321（含 319 透明箭头、321 图库）与种子表数值引用；
  fluent_data.bin/fluent_index/fluent_masks 与直读/系统链优先逻辑。
- 托盘协议（traynotify）、SAS/看门狗相关、品牌门/图标门/来源门（本批不需改门：
  ICO 门数 micpe-icons≥20，本批不动该目录；品牌门扫字面量，本批不新增上游名）。
- 经典回退宿主面（fileexplorer/startmenu/desktopbar 经典路径）：另一线处置，不碰。

## 高风险/需拍板清单（只列不删）

1. **五语 i18n（en/ru/ja/pt/zh）**：common `t!` 宏约 966 处调用点，每串五份进各 Rust exe；
   PE 默认简体中文、用户中文。只留 zh+en（或只 zh）是单项最大成品瘦身，但 diff 巨大、
   截图门/单测有俄语期望（lang! 测试态强制 Ru）、语言切换功能面消失。需拍板语言面去留。
2. **common 图标数据多 exe 重复**：fluent_data.bin 113,780 + fluent_index 62,628 +
   shell_icon/style 等随每个用到的 Rust exe 各嵌一份（explorer/settings/taskmgr/panels）。
   抽共享 DLL 或核心供图可减 zip 数百 KB 级，但改组件部署形态与加载链，属架构决定。
3. **host 单进程托管残留**：`common::host::set_hosted` 全仓零调用，`hosted()` 恒 false，
   `open()` 恒走 spawn 回退；Comp 含已删的 PhotoView/Taskbar/Desktop/Hotkeys。
   整链移除要改 common/lib、settings、shell_icon、taskmgr、rust-settings 多处分支，
   且 `--component` 参数面随之消失。收益小、触面广，建议单独一轮。
4. **services（SSOThread+startup.c autostart，22,018 B）**：PExplorer 的 Shell Service
   Objects 加载与 Run/RunOnce/启动文件夹执行。PE 初始化归 PECMD；但 SSO 是托盘图标
   来源之一（音量/网络等系统托盘），删之可能影响托盘面，autostart 在 PE 是否双跑需实测。
5. **经典开始菜单/快速启动（startmenu.cpp 69,803 + quicklaunch）**：Win11 开始菜单已自研
   （win11startmenu.cpp 191,983）；经典面与另一线「经典回退宿主」相邻，合并时对账，
   本线不先斩。旧图标表（explorer.cpp IconCache 的 IDI_DOCUMENTS 等 40,070 B×十余个
   PExplorer 图标）多为经典面消费，随该面对账一并处置，单删会断经典面引用。
6. **explorer-en.rc 英文资源**：en+zh 两份 .rc 全编译进 core exe（对话框/菜单/字符串双份）。
   PE 为 zh-CN；但 CI runner 为 en-US，截图门可能吃英文对话框。删 en 需先核截图门断言面。
7. **WinXNew 旧键别名**（desktop.cpp 4 处）：cascademenu 的旧名回退读，themes.mic 现行
   只写 MicpeNew。删别名收益极小、触桌面右键面，建议随经典面对账顺手清。
8. **utility PropSheet 基础设施**：旧属性页删后，window.cpp/h 的 PropSheetPage/
   PropertySheetDialog 可能成孤儿；需全仓再核其他对话框是否借用，下一批。
9. **壁纸 wallpaper.jpg 355,794 B**：占 zip 约一成。雪山图为用户定版；降质重压
   （如 q80）可减百 KB 级但动画面质量，需用户看图拍板，不擅自压。
10. **rtaskmgr 依赖面**：native-windows-gui+sysinfo+winapi 三套绑定并存；
    任务管理器「只留必要功能」口径下可审页签（gpu/net/startup/suspect 皆有调用方，
    删页是功能面决定）。需拍板保留页签集。
11. **settings 蓝牙/热点/VPN/代理页**：映像无蓝牙栈时蓝牙页为空转（用户已知的系统面限制）；
    删页减体积但改设置形状，与「设置保留显示/声音/网络与蓝牙/个性化」定版冲突，需拍板。
12. **folder-gallery.ico 与 folder-pictures.ico 内容相同**（各 23,104 B）：321/315 两个
    种子 ID 都须保留资源；可让 .rc 两条目指同一文件删一份源文件（exe 不变、仓库减），
    但文件名与图库语义脱钩，易误读。低收益，可选。

## 体积对比（CI 实测回填）

- 基线 v0.7.24 zip：3,641,578 B。
- 本批预期：core exe 减 appicon 44,993 + micpe-big 44,512 + align 位图 40,898 +
  其余位图 11,564 + 旧对话框资源/代码若干（源字节合计约 150 KB 级，zip 压缩后
  以 CI 实测为准）；仓库减约 260 KB（photoview/pycache/assets/死模块/死资源源文件）。
- CI run：待推送后回填（run 号、success/failure、zip 字节、截图门结论）。

## 第二批（用户 2027-01-02 同意全部）

1. i18n 只留中英：Lang 可选面只剩 Zh/En（设置语言列表 2 项，parse/system 只落 Zh/En）；
   t!/tf! 宏在 release 丢弃 ru/ja/pt 字面量（不进二进制），cfg!(test) 保留俄语期望。
2. 图标抽共享：fluent_data.bin 不再 include_bytes 进每个 Rust exe，改为包内同目录
   共享文件一份（Package/截图安装/说明文档同步），运行时 OnceLock 加载，
   缺失回退自绘字形。builder 集成须把 fluent_data.bin 列入白名单同目录。
3. 清残留链：common::host 单进程托管整删（hosted 恒 false），各调用点简化为
   spawn/同目录 exe 路径，--component 面消失，hide/show desktop 死代码一并删。
