!macro customInstall
  WriteRegStr HKCU "Software\Classes\dreaming-slp" "" "URL:Dreaming-SLP"
  WriteRegStr HKCU "Software\Classes\dreaming-slp" "URL Protocol" ""
  WriteRegStr HKCU "Software\Classes\dreaming-slp\shell\open\command" "" '$\"$appExe$\" $\"%1$\"'
  !ifndef DO_NOT_CREATE_START_MENU_SHORTCUT
    ${IfNot} ${FileExists} "$newStartMenuLink"
      !insertmacro createMenuDirectory
      CreateShortCut "$newStartMenuLink" "$appExe" "" "$appExe" 0 "" "" "${APP_DESCRIPTION}"
      ClearErrors
      WinShell::SetLnkAUMI "$newStartMenuLink" "${APP_ID}"
    ${EndIf}
  !endif
!macroend

!macro customUnInstall
  DeleteRegKey HKCU "Software\Classes\dreaming-slp"
!macroend
