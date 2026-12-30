@echo off
REM Windows wrapper that forwards iosforge commands into WSL 2 without shell re-parsing.
setlocal
if "%IOSFORGE_WSL_DISTRO%"=="" (
  wsl.exe -- sh -c "exec \"$HOME/.local/bin/iosforge\" \"$@\"" _ %*
) else (
  wsl.exe -d "%IOSFORGE_WSL_DISTRO%" -- sh -c "exec \"$HOME/.local/bin/iosforge\" \"$@\"" _ %*
)
exit /b %ERRORLEVEL%
