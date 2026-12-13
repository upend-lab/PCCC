@echo off
setlocal
pushd "%~dp0"
cargo run --release --locked -- %*
set "PCC_EXIT_CODE=%ERRORLEVEL%"
popd
exit /b %PCC_EXIT_CODE%
