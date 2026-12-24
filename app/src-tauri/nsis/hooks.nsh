; Storylight's additions to Tauri's NSIS installer (#1122, JW 456).
;
; v1 installed per user into %LOCALAPPDATA%\Storylight. That is also the data folder: the caches, the logs and bin\ stay there. This installer is per machine
; (Program Files), reads only HKLM, and so would leave v1 beside it. These hooks take v1's program away BY EXACT NAME and nothing else.
; v1's own uninstall.exe is never run: the person can write to it, and this installer is elevated.
;
; Under perMachine the shell context is "all users", so $LOCALAPPDATA, $SMPROGRAMS and $DESKTOP are switched to the current user first and set back after.
; (A non-administrator who types another account's password at the prompt is seen as that account: their v1 stays.)

; Delete one of v1's files, say so in the install log, and remember it if it would not go.
!macro StorylightRemoveOld path
  ${If} ${FileExists} "${path}"
    Delete "${path}"
    ${If} ${FileExists} "${path}"
      DetailPrint "Could not remove the old ${path}"
      StrCpy $R8 "$R8$\r$\n${path}"
    ${Else}
      DetailPrint "Removed the old ${path}"
    ${EndIf}
  ${EndIf}
!macroend

; Before anything is copied: v1's app and relay must not be running, or their files would not delete. Cancelling here leaves v1 as it was.
!macro NSIS_HOOK_PREINSTALL
  SetShellVarContext current
  ${If} ${FileExists} "$LOCALAPPDATA\Storylight\uninstall.exe"
    !insertmacro CheckIfAppIsRunning "$LOCALAPPDATA\Storylight\storylight.exe" "${PRODUCTNAME}"
    !insertmacro CheckIfAppIsRunning "$LOCALAPPDATA\Storylight\storylight-mcp.exe" "${PRODUCTNAME}"
  ${EndIf}
  !insertmacro SetContext
!macroend

; After the new copy is in place. Nothing here stops the install.
!macro NSIS_HOOK_POSTINSTALL
  SetShellVarContext current
  StrCpy $R8 ""
  ; A new copy put INTO the old folder has just overwritten v1's files: they are the new program's now.
  ${If} $INSTDIR != "$LOCALAPPDATA\Storylight"
  ${AndIf} ${FileExists} "$LOCALAPPDATA\Storylight\uninstall.exe"
    ; The shortcuts, only if they open v1's exe.
    !insertmacro IsShortcutTarget "$SMPROGRAMS\${PRODUCTNAME}.lnk" "$LOCALAPPDATA\Storylight\storylight.exe"
    Pop $R7
    ${If} $R7 = 1
      !insertmacro UnpinShortcut "$SMPROGRAMS\${PRODUCTNAME}.lnk"
      !insertmacro StorylightRemoveOld "$SMPROGRAMS\${PRODUCTNAME}.lnk"
    ${EndIf}
    !insertmacro IsShortcutTarget "$DESKTOP\${PRODUCTNAME}.lnk" "$LOCALAPPDATA\Storylight\storylight.exe"
    Pop $R7
    ${If} $R7 = 1
      !insertmacro UnpinShortcut "$DESKTOP\${PRODUCTNAME}.lnk"
      !insertmacro StorylightRemoveOld "$DESKTOP\${PRODUCTNAME}.lnk"
    ${EndIf}

    ; An autostart value, only if it starts v1's exe.
    ReadRegStr $R7 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${PRODUCTNAME}"
    ${If} $R7 == "$LOCALAPPDATA\Storylight\storylight.exe"
    ${OrIf} $R7 == "$\"$LOCALAPPDATA\Storylight\storylight.exe$\""
      DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${PRODUCTNAME}"
      DetailPrint "Removed the old autostart entry"
    ${EndIf}

    !insertmacro StorylightRemoveOld "$LOCALAPPDATA\Storylight\storylight.exe"
    !insertmacro StorylightRemoveOld "$LOCALAPPDATA\Storylight\storylight-mcp.exe"
    !insertmacro StorylightRemoveOld "$LOCALAPPDATA\Storylight\DirectML.dll"
    !insertmacro StorylightRemoveOld "$LOCALAPPDATA\Storylight\dxcompiler.dll"
    !insertmacro StorylightRemoveOld "$LOCALAPPDATA\Storylight\dxil.dll"
    !insertmacro StorylightRemoveOld "$LOCALAPPDATA\Storylight\LICENSE"
    !insertmacro StorylightRemoveOld "$LOCALAPPDATA\Storylight\NOTICE"
    !insertmacro StorylightRemoveOld "$LOCALAPPDATA\Storylight\THIRD-PARTY.md"
    ; Last: it is how a later run knows v1 is still there, so it stays while anything else does.
    ${If} $R8 == ""
      !insertmacro StorylightRemoveOld "$LOCALAPPDATA\Storylight\uninstall.exe"
      ; The entry in Windows' list of installed apps, only if it is v1's. It stays while v1 is only half gone.
      ReadRegStr $R7 HKCU "${UNINSTKEY}" "UninstallString"
      ${If} $R7 == "$\"$LOCALAPPDATA\Storylight\uninstall.exe$\""
        DeleteRegKey HKCU "${UNINSTKEY}"
        DetailPrint "Removed the old entry from the list of installed apps"
      ${EndIf}
    ${EndIf}

    ${If} $R8 != ""
      MessageBox MB_OK|MB_ICONEXCLAMATION "Storylight is installed. These files of the old copy could not be removed:$R8" /SD IDOK
    ${EndIf}
  ${EndIf}
  !insertmacro SetContext
!macroend
