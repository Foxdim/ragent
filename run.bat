@echo off
chcp 65001 >nul
setlocal

rem Cagrildigi dizini calisma dizini olarak kaydet; script dizinine gec.
if not defined RAGENT_CWD set "RAGENT_CWD=%CD%"
cd /d "%~dp0"

where cargo >nul 2>nul
if errorlevel 1 (
  if exist "%USERPROFILE%\.ragent\bin\ragent.exe" goto installed
  echo [HATA] cargo bulunamadi. Rust kur: https://rustup.rs
  exit /b 1
)

cargo run --locked --release -- %*
exit /b %errorlevel%

:installed
"%USERPROFILE%\.ragent\bin\ragent.exe" %*
exit /b %errorlevel%
