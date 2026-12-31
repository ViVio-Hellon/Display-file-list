' ===================================================================
'  ファイル名一覧取得  ブラウザ版で起動(予備。コンソールを出さない)
'  同じフォルダの exe を --browser で起こします(Python は使いません)。
'  ふだんは「ファイル名一覧取得.exe」(デスクトップ版)を使ってください。
'  起動しないときは start.bat を使うと理由が表示されます。
'  --- keep this file in CP932 (Shift-JIS) with CRLF line endings ---
' ===================================================================
Option Explicit
Const APP_NAME = "ファイル名一覧取得"
Dim shell, fso, here, exe, name
Set shell = CreateObject("WScript.Shell")
Set fso = CreateObject("Scripting.FileSystemObject")
here = fso.GetParentFolderName(WScript.ScriptFullName)
exe = ""
For Each name In Array("ファイル名一覧取得.exe", "FileListTool.exe")
    If exe = "" And fso.FileExists(fso.BuildPath(here, name)) Then exe = fso.BuildPath(here, name)
Next
If exe = "" Then
    MsgBox "ファイル名一覧取得.exe が見つかりません。" & vbCrLf & "Start.vbs と同じフォルダに置いてください。" & vbCrLf & here, vbCritical, APP_NAME
    WScript.Quit 1
End If
shell.CurrentDirectory = here
shell.Run """" & exe & """ --browser", 0, False
