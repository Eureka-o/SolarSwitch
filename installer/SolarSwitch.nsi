!define APP_NAME "SolarSwitch"
!define APP_ID "SolarSwitch"
!define LEGACY_APP_ID "AutoDarkModeLite"
!define APP_VERSION "1.0.1"
!define APP_EXE "SolarSwitch.exe"
!define LEGACY_APP_EXE "AutoDarkModeLite.exe"
!define UNINSTALL_REG_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\SolarSwitch"
!define RUN_REG_KEY "SOFTWARE\Microsoft\Windows\CurrentVersion\Run"
!define APPROVED_REG_KEY "SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"

!ifndef BIN_PATH
  !define BIN_PATH "..\target\x86_64-pc-windows-msvc\release\SolarSwitch.exe"
!endif

!ifndef OUT_FILE
  !define OUT_FILE "SolarSwitch-Setup.exe"
!endif

Unicode True
ManifestDPIAware True
RequestExecutionLevel user
SetCompressor /SOLID lzma

Name "${APP_NAME}"
OutFile "${OUT_FILE}"
InstallDir "$LOCALAPPDATA\Programs\SolarSwitch"
InstallDirRegKey HKCU "${UNINSTALL_REG_KEY}" "InstallLocation"

VIProductVersion "${APP_VERSION}.0"
VIAddVersionKey "ProductName" "${APP_NAME}"
VIAddVersionKey "FileDescription" "${APP_NAME} Installer"
VIAddVersionKey "FileVersion" "${APP_VERSION}"
VIAddVersionKey "ProductVersion" "${APP_VERSION}"
VIAddVersionKey "LegalCopyright" "SolarSwitch"

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "Sections.nsh"

!define MUI_ICON "..\assets\app.ico"
!define MUI_UNICON "..\assets\app.ico"
!define MUI_ABORTWARNING
!define MUI_COMPONENTSPAGE_SMALLDESC

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES

!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "立即启动 ${APP_NAME}（托盘静默运行）"
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "SimpChinese"

!macro STOP_RUNNING_APP UN_PREFIX
Function ${UN_PREFIX}StopRunningApp
  ${If} ${FileExists} "$INSTDIR\${APP_EXE}"
    nsExec::ExecToStack '"$INSTDIR\${APP_EXE}" --exit'
    Pop $0
    Pop $1
    Sleep 400
  ${EndIf}

  ${If} ${FileExists} "$INSTDIR\${LEGACY_APP_EXE}"
    nsExec::ExecToStack '"$INSTDIR\${LEGACY_APP_EXE}" --exit'
    Pop $0
    Pop $1
    Sleep 300
  ${EndIf}

  ClearErrors
  ${If} ${FileExists} "$INSTDIR\${APP_EXE}"
    FileOpen $0 "$INSTDIR\${APP_EXE}" a
    ${If} ${Errors}
      nsExec::ExecToStack '"$SYSDIR\taskkill.exe" /F /IM "${APP_EXE}"'
      Pop $0
      Pop $1
      Sleep 350
    ${Else}
      FileClose $0
    ${EndIf}
  ${EndIf}
FunctionEnd
!macroend

!insertmacro STOP_RUNNING_APP ""
!insertmacro STOP_RUNNING_APP "un."

Function SetShortcutAppUserModelId
  Exch $R0 ; shortcut path
  Push $0
  Push $1
  Push $2
  Push $3
  Push $4
  Push $9

  ; Initialize STA COM for current installer thread
  System::Call 'ole32::CoInitializeEx(p 0, i 2) i.r9'

  ; SHGetPropertyStoreFromParsingName(path, NULL, GPS_READWRITE=2, IID_IPropertyStore, &pps)
  System::Call 'shell32::SHGetPropertyStoreFromParsingName(w R0, p 0, i 2, g "{886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99}", *p .r1) i.r0'
  ${If} $0 == 0
  ${AndIf} $1 != 0
    ; PKEY_AppUserModel_ID = {9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3}, pid 5
    System::Call '*(g "{9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3}", i 5) p.r2'

    ; Allocate wide string buffer for VT_LPWSTR (vt = 31)
    System::StrAlloc 64
    Pop $4
    System::Call 'kernel32::lstrcpynW(p r4, w "${APP_ID}", i 64)'
    System::Call '*(&i2 31, &i2 0, &i2 0, &i2 0, p r4, i 0) p.r3'

    ; IPropertyStore::SetValue (vtbl 6), Commit (vtbl 7), Release (vtbl 2)
    System::Call '$1->6(p r2, p r3) i.r0'
    ${If} $0 == 0
      System::Call '$1->7() i.r0'
    ${EndIf}
    System::Call '$1->2()'

    System::Free $3
    System::Free $4
    System::Free $2
  ${EndIf}

  ${If} $9 == 0
  ${OrIf} $9 == 1
    System::Call 'ole32::CoUninitialize()'
  ${EndIf}

  Pop $9
  Pop $4
  Pop $3
  Pop $2
  Pop $1
  Pop $0
  Pop $R0
FunctionEnd

Section "主程序（必选）" SecMain
  SectionIn RO

  Call StopRunningApp
  SetOutPath "$INSTDIR"

  ; Migrate legacy AutoDarkModeLite config/state into portable install folder on first upgrade
  ${If} ${FileExists} "$LOCALAPPDATA\Programs\AutoDarkModeLite\config.json"
  ${AndIfNot} ${FileExists} "$INSTDIR\config.json"
    CopyFiles /SILENT "$LOCALAPPDATA\Programs\AutoDarkModeLite\config.json" "$INSTDIR\config.json"
  ${EndIf}
  ${If} ${FileExists} "$LOCALAPPDATA\Programs\AutoDarkModeLite\state.json"
  ${AndIfNot} ${FileExists} "$INSTDIR\state.json"
    CopyFiles /SILENT "$LOCALAPPDATA\Programs\AutoDarkModeLite\state.json" "$INSTDIR\state.json"
  ${EndIf}
  ${If} ${FileExists} "$APPDATA\AutoDarkModeLite\config.json"
  ${AndIfNot} ${FileExists} "$INSTDIR\config.json"
    CopyFiles /SILENT "$APPDATA\AutoDarkModeLite\config.json" "$INSTDIR\config.json"
  ${EndIf}
  ${If} ${FileExists} "$APPDATA\AutoDarkModeLite\state.json"
  ${AndIfNot} ${FileExists} "$INSTDIR\state.json"
    CopyFiles /SILENT "$APPDATA\AutoDarkModeLite\state.json" "$INSTDIR\state.json"
  ${EndIf}

  ; Clean obsolete AutoDarkModeLite binaries/logs/shortcuts if upgrading in place
  Delete "$INSTDIR\${LEGACY_APP_EXE}"
  Delete "$INSTDIR\AutoDarkModeLite.dll"
  Delete "$INSTDIR\AutoDarkModeLite.deps.json"
  Delete "$INSTDIR\AutoDarkModeLite.runtimeconfig.json"
  Delete "$INSTDIR\AutoDarkModeLite.pdb"
  Delete "$SMPROGRAMS\AutoDarkMode Lite.lnk"
  Delete "$DESKTOP\AutoDarkMode Lite.lnk"
  DeleteRegValue HKCU "${RUN_REG_KEY}" "${LEGACY_APP_ID}"
  DeleteRegValue HKCU "${APPROVED_REG_KEY}" "${LEGACY_APP_ID}"

  File "/oname=${APP_EXE}" "${BIN_PATH}"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  ; Start Menu shortcut with explicit AppUserModelID for Windows 11 Toast notifications
  CreateDirectory "$SMPROGRAMS"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0
  Push "$SMPROGRAMS\${APP_NAME}.lnk"
  Call SetShortcutAppUserModelId

  ; Toast AppUserModelID + solarswitch:// URL protocol
  WriteRegStr HKCU "Software\Classes\AppUserModelId\${APP_ID}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "Software\Classes\AppUserModelId\${APP_ID}" "IconBackgroundColor" "FF202020"
  WriteRegStr HKCU "Software\Classes\solarswitch" "" "URL:${APP_NAME} Protocol"
  WriteRegStr HKCU "Software\Classes\solarswitch" "URL Protocol" ""
  WriteRegStr HKCU "Software\Classes\solarswitch\shell\open\command" "" '"$INSTDIR\${APP_EXE}" "%1"'

  ; Windows Settings -> Installed Apps metadata
  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "Publisher" "SolarSwitch"
  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "DisplayIcon" "$INSTDIR\${APP_EXE},0"
  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_REG_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_REG_KEY}" "NoRepair" 1
  WriteRegDWORD HKCU "${UNINSTALL_REG_KEY}" "EstimatedSize" 650
SectionEnd

Section "开机自动启动（静默驻留托盘）" SecAutostart
  WriteRegStr HKCU "${RUN_REG_KEY}" "${APP_ID}" '"$INSTDIR\${APP_EXE}" --autostart'
  WriteRegBin HKCU "${APPROVED_REG_KEY}" "${APP_ID}" 020000000000000000000000
SectionEnd

Section "创建桌面快捷方式" SecDesktop
  CreateShortCut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0
SectionEnd

Section -PostInstall
  ${IfNot} ${SectionIsSelected} ${SecAutostart}
    DeleteRegValue HKCU "${RUN_REG_KEY}" "${APP_ID}"
    DeleteRegValue HKCU "${APPROVED_REG_KEY}" "${APP_ID}"
  ${EndIf}
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd

Function .onInit
  ; On upgrade, preserve autostart preference if already installed and disabled
  ReadRegStr $0 HKCU "${UNINSTALL_REG_KEY}" "InstallLocation"
  ${If} $0 != ""
    ReadRegStr $1 HKCU "${RUN_REG_KEY}" "${APP_ID}"
    ${If} $1 == ""
      !insertmacro UnselectSection ${SecAutostart}
    ${EndIf}
  ${EndIf}
FunctionEnd

LangString DESC_SecMain ${LANG_SIMPCHINESE} "安装 ${APP_NAME} 单文件主程序（纯 Win32 原生 Rust 版），配置与日志保存在安装目录内。"
LangString DESC_SecAutostart ${LANG_SIMPCHINESE} "写入 HKCU Run 与 StartupApproved 注册表，使用 --autostart 静默随系统登录启动（可在托盘右键菜单随时开关）。"
LangString DESC_SecDesktop ${LANG_SIMPCHINESE} "在桌面创建 ${APP_NAME} 快捷方式。"

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecMain} $(DESC_SecMain)
  !insertmacro MUI_DESCRIPTION_TEXT ${SecAutostart} $(DESC_SecAutostart)
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} $(DESC_SecDesktop)
!insertmacro MUI_FUNCTION_DESCRIPTION_END

Section "Uninstall"
  Call un.StopRunningApp

  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\uninstall.exe"
  Delete "$SMPROGRAMS\${APP_NAME}.lnk"
  Delete "$DESKTOP\${APP_NAME}.lnk"

  DeleteRegValue HKCU "${RUN_REG_KEY}" "${APP_ID}"
  DeleteRegValue HKCU "${APPROVED_REG_KEY}" "${APP_ID}"
  DeleteRegKey HKCU "Software\Classes\AppUserModelId\${APP_ID}"
  DeleteRegKey HKCU "Software\Classes\solarswitch"
  DeleteRegKey HKCU "${UNINSTALL_REG_KEY}"

  ${IfNot} ${Silent}
    MessageBox MB_YESNO|MB_ICONQUESTION "是否同时删除安装目录内的配置文件与日志（config.json / state.json / solarswitch.log）？" IDNO skip_cfg_prompt
      Delete "$INSTDIR\config.json"
      Delete "$INSTDIR\state.json"
      Delete "$INSTDIR\solarswitch.log"
      Delete "$INSTDIR\lite.log"
skip_cfg_prompt:
  ${EndIf}

  RMDir "$INSTDIR"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd
