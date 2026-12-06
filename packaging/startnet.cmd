@echo off
rem MICPE-Shell startnet 备选片段：优先交给 PECMD 拉起外壳（SYSTEM 会话），不设置 Winlogon Shell。
rem 把本片段并入映像的 startnet.cmd；PECMD 主配置里应包含 packaging\PECMD.ini 的建链与 SHEL 行。
rem 单组件+dll：主 exe MICPE-Shell.exe 与 MICPE-ShellHook.dll 同目录放 %WinDir%\System32\MICPE\MICPE-Shell\（必须同目录）。
if exist "%WinDir%\System32\PECMD.EXE" (
  start "" "%WinDir%\System32\PECMD.EXE" MAIN "%WinDir%\System32\PECMD.INI"
) else (
  rem 无 PECMD 时的兜底：同样建硬调用链接（已有原生文件不覆盖），再直接拉起外壳
  if not exist "%WinDir%\System32\explorer.exe" mklink /H "%WinDir%\System32\explorer.exe" "%WinDir%\System32\MICPE\MICPE-Shell\MICPE-Shell.exe" >nul 2>&1
  if not exist "%WinDir%\System32\explorer.exe" mklink "%WinDir%\System32\explorer.exe" "%WinDir%\System32\MICPE\MICPE-Shell\MICPE-Shell.exe" >nul 2>&1
  if not exist "%WinDir%\System32\taskmgr.exe" mklink /H "%WinDir%\System32\taskmgr.exe" "%WinDir%\System32\MICPE\MICPE-Shell\MICPE-Shell.exe" >nul 2>&1
  if not exist "%WinDir%\System32\taskmgr.exe" mklink "%WinDir%\System32\taskmgr.exe" "%WinDir%\System32\MICPE\MICPE-Shell\MICPE-Shell.exe" >nul 2>&1
  start "" "%WinDir%\System32\MICPE\MICPE-Shell\MICPE-Shell.exe"
)
