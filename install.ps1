$ErrorActionPreference = 'Stop'
$root = Join-Path $HOME '.ragent'
New-Item -ItemType Directory -Force $root | Out-Null
$arm = $env:PROCESSOR_ARCHITECTURE -eq 'ARM64'
$nodeArch = if ($arm) { 'arm64' } else { 'x64' }
$name = "node-v24.24.0-win-$nodeArch"
$env:PATH = "$HOME\.cargo\bin;$root\$name;$env:PATH"
if ($args -notcontains '--package-only' -and !(Get-Command cargo -ErrorAction SilentlyContinue)) {
    $arch = if ($arm) { 'aarch64' } else { 'x86_64' }
    $url = "https://static.rust-lang.org/rustup/dist/$arch-pc-windows-msvc/rustup-init.exe"
    $exe = Join-Path $root 'rustup-init.exe'
    Invoke-WebRequest -UseBasicParsing $url -OutFile $exe
    $digest = (Invoke-RestMethod "$url.sha256").Trim().Split(' ')[0]
    if ((Get-FileHash $exe).Hash -ne $digest) { throw 'Rust checksum failed' }
    & $exe -y --profile minimal --no-modify-path
    if ($LASTEXITCODE -ne 0) { throw 'Rust installation failed. Check Visual Studio C++ Build Tools.' }
}
$nodeVersion = if (Get-Command node -ErrorAction SilentlyContinue) { [version]((& node --version).TrimStart('v')) } else { [version]'0.0.0' }
if (!(Get-Command npm.cmd -ErrorAction SilentlyContinue) -or $nodeVersion -lt [version]'22.13.0' -or ($nodeVersion.Major -eq 23 -and $nodeVersion.Minor -lt 4)) {
    $hash = if ($arm) { 'e182bd1026a6811c5ef22d8380dcc0bbb78006f752ee911f830f9b418e0da22f' } else { '97cde0e6f2bfc44422cdb37ea507ca06f257b8bd70852ee532d44684e46561fc' }
    $zip = Join-Path $root 'node.zip'
    Invoke-WebRequest -UseBasicParsing "https://nodejs.org/dist/v24.24.0/$name.zip" -OutFile $zip
    if ((Get-FileHash $zip).Hash -ne $hash) { throw 'Node.js checksum failed' }
    Expand-Archive -Force $zip $root
    Remove-Item -LiteralPath $zip
}
& node (Join-Path $PSScriptRoot 'install.mjs') @args
exit $LASTEXITCODE
