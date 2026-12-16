!macro KAARROT_END_PROCESS exe
  !if "${INSTALLMODE}" == "currentUser"
    nsis_tauri_utils::FindProcessCurrentUser "${exe}"
  !else
    nsis_tauri_utils::FindProcess "${exe}"
  !endif
  Pop $R0
  ${If} $R0 = 0
    ${IfNot} ${Silent}
    ${AndIf} $PassiveMode != 1
      ${If} ${Cmd} `MessageBox MB_OKCANCEL|MB_ICONEXCLAMATION "Kaarrot's background service (${exe}) is still running. Click OK to end it and continue." IDCANCEL`
        Abort
      ${EndIf}
    ${EndIf}
    !if "${INSTALLMODE}" == "currentUser"
      nsis_tauri_utils::KillProcessCurrentUser "${exe}"
    !else
      nsis_tauri_utils::KillProcess "${exe}"
    !endif
    Pop $R0
    Sleep 500
    !if "${INSTALLMODE}" == "currentUser"
      nsis_tauri_utils::FindProcessCurrentUser "${exe}"
    !else
      nsis_tauri_utils::FindProcess "${exe}"
    !endif
    Pop $R0
    ${If} $R0 = 0
      ${IfNot} ${Silent}
        MessageBox MB_OK|MB_ICONSTOP "Kaarrot couldn't end its background service (${exe}). End it in Task Manager, then run this again."
      ${EndIf}
      Abort
    ${EndIf}
  ${EndIf}
!macroend

!macro KAARROT_STOP_BACKGROUND_SERVICE
  ${If} ${FileExists} "$INSTDIR\kaarrot.exe"
    nsExec::Exec '"$INSTDIR\kaarrot.exe" daemon stop'
    Pop $R0
  ${EndIf}
  !insertmacro KAARROT_END_PROCESS "kaarrotd.exe"
  !insertmacro KAARROT_END_PROCESS "kaarrot-pool.exe"
!macroend

!macro KAARROT_FORGET_SYSTEM_CHANGES
  ${If} ${FileExists} "$INSTDIR\kaarrot.exe"
    ${If} ${Silent}
    ${OrIf} $PassiveMode = 1
    ${OrIf} ${Cmd} `MessageBox MB_YESNO|MB_ICONQUESTION "Also remove Kaarrot's .test entries from the hosts file and its local certificate authority from the trusted list?$\n$\nYour sites and databases are kept either way." IDYES`
      nsExec::Exec '"$INSTDIR\kaarrot.exe" uninstall-cleanup'
      Pop $R0
    ${EndIf}
  ${EndIf}
!macroend

!macro KAARROT_VC_RUNTIME_IN_VIEW view
  SetRegView ${view}
  ReadRegDWORD $R2 HKLM "SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64" "Installed"
  ReadRegDWORD $R3 HKLM "SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64" "Major"
  ReadRegDWORD $R4 HKLM "SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64" "Minor"
  SetRegView lastused
  ${If} $R2 = 1
    ${If} $R3 > 14
      StrCpy $R1 1
    ${ElseIf} $R3 = 14
    ${AndIf} $R4 >= 30
      StrCpy $R1 1
    ${EndIf}
  ${EndIf}
!macroend

!macro KAARROT_ENSURE_VC_RUNTIME
  ${If} ${FileExists} "$INSTDIR\redist\vc_redist.x64.exe"
    StrCpy $R1 0
    !insertmacro KAARROT_VC_RUNTIME_IN_VIEW 64
    !insertmacro KAARROT_VC_RUNTIME_IN_VIEW 32
    ${If} $R1 = 0
      DetailPrint "Installing the Microsoft Visual C++ runtime…"
      ExecWait '"$INSTDIR\redist\vc_redist.x64.exe" /install /quiet /norestart' $R0
      ${If} $R0 <> 0
      ${AndIf} $R0 <> 3010
      ${AndIf} $R0 <> 1638
        DetailPrint "The Visual C++ runtime was not installed (code $R0); Kaarrot's Doctor explains how to install it."
      ${EndIf}
    ${EndIf}
    Delete "$INSTDIR\redist\vc_redist.x64.exe"
    RMDir "$INSTDIR\redist"
  ${EndIf}
!macroend

!macro KAARROT_REPLACE_CLI_INSTALL
  ReadRegStr $R0 HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\Kaarrot CLI" "InstallLocation"
  ${If} $R0 != ""
  ${AndIf} ${FileExists} "$R0\uninstall.exe"
    ExecWait '"$R0\uninstall.exe" /S /KEEP _?=$R0'
    Delete "$R0\uninstall.exe"
    RMDir "$R0"
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro KAARROT_REPLACE_CLI_INSTALL
  !insertmacro KAARROT_STOP_BACKGROUND_SERVICE
!macroend

!macro KAARROT_REGISTER_HOSTS_TASK
  ${If} ${FileExists} "$INSTDIR\kaarrot-helper.exe"
    nsExec::Exec '"$INSTDIR\kaarrot-helper.exe" register-hosts-task'
    Pop $R0
  ${EndIf}
!macroend

!macro KAARROT_PATH action
  ${If} ${FileExists} "$INSTDIR\kaarrot.exe"
    nsExec::Exec '"$INSTDIR\kaarrot.exe" path ${action}'
    Pop $R0
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !insertmacro KAARROT_ENSURE_VC_RUNTIME
  !insertmacro KAARROT_REGISTER_HOSTS_TASK
  !insertmacro KAARROT_PATH "add-self"
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro KAARROT_FORGET_SYSTEM_CHANGES
  !insertmacro KAARROT_STOP_BACKGROUND_SERVICE
  !insertmacro KAARROT_PATH "remove-self"
  ${If} ${FileExists} "$INSTDIR\kaarrot-helper.exe"
    nsExec::Exec '"$INSTDIR\kaarrot-helper.exe" unregister-hosts-task'
    Pop $R0
  ${EndIf}
!macroend
