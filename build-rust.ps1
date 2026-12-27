# Arma e instala MacDock Rust (la version ligera). No toca al MacDock clasico.
#
# Uso:
#   powershell -ExecutionPolicy Bypass -File build-rust.ps1
#
# Necesita Rust (cargo). Si no lo tienes, pega esto una vez en PowerShell:
#   Invoke-WebRequest https://win.rustup.rs/x86_64 -OutFile $env:TEMP\rustup-init.exe; & $env:TEMP\rustup-init.exe -y --default-host x86_64-pc-windows-gnu --profile minimal
#
# Queda en: %LOCALAPPDATA%\MacDock\rust\MacDock-Rust.exe  (y una copia en dist\MacDock-Rust.exe)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
$proj = Join-Path $root "rust"

# cargo recien instalado a veces no esta en el PATH de esta ventana todavia
$cargo = (Get-Command cargo -ErrorAction SilentlyContinue).Source
if (-not $cargo) { $cargo = Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe" }
if (-not (Test-Path $cargo)) { throw "No encontre Rust (cargo). Instalalo con el comando de arriba de este archivo y vuelve a intentar." }

Write-Host "Armando MacDock Rust (la primera vez tarda un par de minutos)..."
Push-Location $proj
try {
    # cargo escribe su avance como "error" de consola; que PowerShell no lo tome como falla
    $ErrorActionPreference = "Continue"
    & $cargo build --release
    $ErrorActionPreference = "Stop"
    if ($LASTEXITCODE -ne 0) { throw "No se pudo armar. Copia el error de arriba y mandamelo." }
} finally { Pop-Location }

$built = Join-Path $proj "target\release\macdock-rs.exe"
$dir = Join-Path $env:LOCALAPPDATA "MacDock\rust"
$exe = Join-Path $dir "MacDock-Rust.exe"
New-Item -ItemType Directory -Force $dir, (Join-Path $root "dist") | Out-Null

# si ya estaba abierto, se cierra para poder reemplazarlo (al cerrarse regresa la barra de Windows)
$running = Get-Process -Name "MacDock-Rust" -ErrorAction SilentlyContinue
if ($running) {
    $running | Stop-Process -Force
    Start-Sleep -Milliseconds 600
    # se cerro de golpe: la siguiente vez que abra, el dock arregla la barra solo
}
Copy-Item $built $exe -Force
Copy-Item $built (Join-Path $root "dist\MacDock-Rust.exe") -Force

$kb = [math]::Round((Get-Item $exe).Length / 1KB)
Write-Host "Listo: $exe ($kb KB)"
Write-Host "Abriendo MacDock Rust... (si el clasico esta abierto, te pregunta si lo cierra)"
Start-Process $exe
