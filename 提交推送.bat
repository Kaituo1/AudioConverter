@echo off
cd /d "E:\个人作品\AudioConverter"
git add -A
set /p MSG="Commit message (Enter for default): "
if "%MSG%"=="" set MSG=update
git commit -m "%MSG%"
git push origin main
pause
