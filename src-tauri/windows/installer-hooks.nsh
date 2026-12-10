Function un.LocalDevBridgeRemoveData
  Exch $0
  Push $1
  Push $2
  Push $3
  Push $4
  System::Call 'kernel32::GetFileAttributesW(w r0) i .r1'
  ${If} $1 != -1
    IntOp $2 $1 & 0x10
    ${If} $2 = 0
      Delete "$0"
    ${Else}
      IntOp $2 $1 & 0x400
      ${If} $2 = 0
        ClearErrors
        FindFirst $3 $4 "$0\*"
        ${IfNot} ${Errors}
          ${Do}
            ${If} $4 != "."
            ${AndIf} $4 != ".."
              Push "$0\$4"
              Call un.LocalDevBridgeRemoveData
            ${EndIf}
            FindNext $3 $4
          ${LoopUntil} ${Errors}
          FindClose $3
        ${EndIf}
      ${EndIf}
      RMDir "$0"
    ${EndIf}
  ${EndIf}
  Pop $4
  Pop $3
  Pop $2
  Pop $1
  Pop $0
FunctionEnd

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
  ${AndIf} $DeleteAppDataCheckboxState = 1
    System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR\data") i .r0'
    IntOp $0 $0 & 0x410
    ${If} $0 = 0x10
    ${AndIf} ${FileExists} "$INSTDIR\data\.localdevbridge-data"
      Push "$INSTDIR\data"
      Call un.LocalDevBridgeRemoveData
      RMDir "$INSTDIR"
    ${EndIf}
  ${EndIf}
!macroend
