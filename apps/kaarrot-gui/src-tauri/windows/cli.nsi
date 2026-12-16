Unicode true
ManifestDPIAware true
SetCompressor /SOLID lzma

!include MUI2.nsh
!include LogicLib.nsh
!include FileFunc.nsh
!insertmacro un.GetParameters
!insertmacro un.GetOptions

!define PRODUCTNAME "Kaarrot CLI"
!define INSTALLMODE "perMachine"
!define UNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${PRODUCTNAME}"
!define APPKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Kaarrot"

Name "${PRODUCTNAME}"
OutFile "${OUTFILE}"
InstallDir "$PROGRAMFILES64\${PRODUCTNAME}"
RequestExecutionLevel admin
!addplugindir "${PLUGINS}"

VIProductVersion "0.0.0.0"
VIAddVersionKey "ProductName" "${PRODUCTNAME}"
VIAddVersionKey "FileDescription" "${PRODUCTNAME} setup"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "Kaarrot"

Var PassiveMode

!include "hooks.nsh"

!insertmacro MUI_PAGE_LICENSE "${LICENSEFILE}"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Function .onInit
  SetRegView 64
  StrCpy $PassiveMode 0
  ReadRegStr $R0 HKLM "${APPKEY}" "DisplayName"
  ${If} $R0 != ""
    ${IfNot} ${Silent}
      MessageBox MB_OK|MB_ICONINFORMATION "Kaarrot is already installed, and it includes the command line. Open a new terminal and run: kaarrot"
    ${EndIf}
    SetErrorLevel 3
    Quit
  ${EndIf}
  ReadRegStr $R0 HKLM "${UNINSTKEY}" "InstallLocation"
  ${If} $R0 != ""
    StrCpy $INSTDIR $R0
  ${EndIf}
FunctionEnd

Section "Install"
  SetOutPath "$INSTDIR"
  !insertmacro KAARROT_STOP_BACKGROUND_SERVICE

  File "${BINDIR}\kaarrot.exe"
  File "${BINDIR}\kaarrotd.exe"
  File "${BINDIR}\kaarrot-helper.exe"
  File "${BINDIR}\kaarrot-pool.exe"
  File /oname=LICENSE "${LICENSEFILE}"
  SetOutPath "$INSTDIR\redist"
  File "${REDIST}"
  SetOutPath "$INSTDIR"

  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKLM "${UNINSTKEY}" "DisplayName" "${PRODUCTNAME}"
  WriteRegStr HKLM "${UNINSTKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${UNINSTKEY}" "Publisher" "Kaarrot"
  WriteRegStr HKLM "${UNINSTKEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${UNINSTKEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKLM "${UNINSTKEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKLM "${UNINSTKEY}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINSTKEY}" "NoRepair" 1

  !insertmacro NSIS_HOOK_POSTINSTALL
SectionEnd

Function un.onInit
  SetRegView 64
  StrCpy $PassiveMode 0
FunctionEnd

Section "Uninstall"
  ${un.GetParameters} $R9
  ClearErrors
  ${un.GetOptions} $R9 "/KEEP" $R8
  ${If} ${Errors}
    !insertmacro KAARROT_FORGET_SYSTEM_CHANGES
  ${EndIf}
  !insertmacro KAARROT_STOP_BACKGROUND_SERVICE
  !insertmacro KAARROT_PATH "remove-self"
  ${If} ${FileExists} "$INSTDIR\kaarrot-helper.exe"
    nsExec::Exec '"$INSTDIR\kaarrot-helper.exe" unregister-hosts-task'
    Pop $R0
  ${EndIf}

  Delete "$INSTDIR\kaarrot.exe"
  Delete "$INSTDIR\kaarrotd.exe"
  Delete "$INSTDIR\kaarrot-helper.exe"
  Delete "$INSTDIR\kaarrot-pool.exe"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR\redist"
  RMDir "$INSTDIR"
  DeleteRegKey HKLM "${UNINSTKEY}"
SectionEnd
