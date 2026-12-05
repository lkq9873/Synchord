; electron-builder's NSIS installer copies itself into
; %LOCALAPPDATA%\<package>-updater so that electron-updater can download
; differential updates against it. Synchord has no auto-update, so the copy --
; as large as the installer -- only takes space. Removed once installation is
; done; the folder goes too when nothing else is in it.
!macro customInstall
  !ifdef APP_INSTALLER_STORE_FILE
    Delete "$LOCALAPPDATA\${APP_INSTALLER_STORE_FILE}"
    RMDir "$LOCALAPPDATA\${APP_PACKAGE_NAME}-updater"
  !endif
!macroend
