@echo off
rem Started by the script tool (cut page "start"): %1 = python.exe.
rem Paths (ch04, 2B, BAR, output root) come from the tool as NEWS_CUT_* environment variables.
rem Exit 0 (end time reached, or stopped from the cut page) ends this loop; anything else restarts in 10 s.
rem Keep this file ASCII: cmd reads batch files in the system code page.
cd /d "%~dp0"
:loop
"%~1" -X utf8 -m news_cut watch >> "%NEWS_CUT_ROOT%\watch_console.log" 2>&1
if %errorlevel%==0 goto :eof
echo %date% %time% watch exited unexpectedly (code %errorlevel%), restarting in 10 s >> "%NEWS_CUT_ROOT%\watch_console.log"
rem ping, not timeout: with no console (started from the app) timeout returns at once
ping -n 11 127.0.0.1 >nul
goto loop
