@echo off
setlocal
pushd "%~dp0"
cargo clean -p pccv1 --release
if errorlevel 1 (
    set "PCC_EXIT_CODE=%ERRORLEVEL%"
    popd
    exit /b %PCC_EXIT_CODE%
)
cargo run --release --locked -- %*
set "PCC_EXIT_CODE=%ERRORLEVEL%"
popd
exit /b %PCC_EXIT_CODE%
