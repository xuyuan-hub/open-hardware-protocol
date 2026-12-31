Unicode true
!include "MUI2.nsh"
Name "Scientex OHP"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "Scientex OHP"
VIAddVersionKey "FileDescription" "Scientex OHP 安装程序"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "Scientex"
OutFile "${OUTPUTDIR}\Scientex-OHP-Setup-x64.exe"
InstallDir "$LOCALAPPDATA\Programs\Scientex OHP"
RequestExecutionLevel user
SetCompressor /SOLID lzma
!define APP "$INSTDIR\${VERSION}\scientex-ohp.exe"
!define MUI_FINISHPAGE_RUN "${APP}"
!define MUI_FINISHPAGE_RUN_TEXT "打开 OHP，设置连接平台和开机自启"
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"
Section
  SetShellVarContext current
  ; A previous connector may still be serving a printer. Do not stop it
  ; or overwrite its running executable during the upgrade.
  SetOutPath "$INSTDIR\${VERSION}"
  SetOverwrite ifdiff
  File "${BINDIR}/scientex-ohp.exe"
  SetOverwrite on
  CreateShortcut "$SMPROGRAMS\Scientex OHP.lnk" "${APP}"
  SetOutPath "$INSTDIR"
  File /oname=LICENSE-OHP "../LICENSE"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ScientexOHP" "DisplayName" "Scientex OHP"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ScientexOHP" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ScientexOHP" "UninstallString" '"$INSTDIR\Uninstall.exe"'
SectionEnd
Section "Uninstall"
  SetShellVarContext current
  IfFileExists "$LOCALAPPDATA\Scientex\OHP\startup\ohp.exe" 0 cleanup
  ExecWait '"${APP}" --disable-autostart' $0
  StrCmp $0 "0" cleanup
  MessageBox MB_OK|MB_ICONEXCLAMATION "请先关闭 OHP 开机自启，再卸载。" /SD IDOK
  Abort
  cleanup:
  Delete "$SMPROGRAMS\Scientex OHP.lnk"
  Delete "${APP}"
  RMDir "$INSTDIR\${VERSION}"
  Delete "$INSTDIR\scientex-ohp.exe"
  Delete "$INSTDIR\LICENSE-OHP"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ScientexOHP"
SectionEnd
