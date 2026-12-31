@echo off
rem  --- keep this file in CP932 (Shift-JIS) with CRLF line endings ---
chcp 932 >nul 2>&1
rem  ファイル名一覧取得  診断起動(ブラウザ版・コンソールに経過を表示)
rem      start.bat            そのまま起動
rem      start.bat --check    環境の確認だけして終わる
setlocal
pushd "%~dp0" || (echo [エラー] フォルダに移動できません: %~dp0 & pause & exit /b 1)
title ファイル名一覧取得 - 診断起動 (この窓は閉じないでください)
set "EXE="
if exist "ファイル名一覧取得.exe" set "EXE=ファイル名一覧取得.exe"
if not defined EXE if exist "FileListTool.exe" set "EXE=FileListTool.exe"
if not defined EXE (
    echo [エラー] ファイル名一覧取得.exe が見つかりません。start.bat と同じフォルダに置いてください。
    pause
    exit /b 1
)
"%EXE%" --browser --console %*
echo.
echo 終了コード %errorlevel%
pause
popd
