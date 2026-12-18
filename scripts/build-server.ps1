# Compila LLMCC Server para Linux (x86_64 y aarch64, binarios estáticos musl)
# desde Windows y deja los .tar.gz (+ .sha256) en target\server-dist (o en
# $CARGO_TARGET_DIR\server-dist).
# Requisitos: rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl;
#             pip install ziglang; cargo install cargo-zigbuild.
$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
Push-Location "$root\app"
npm run build:web
if ($LASTEXITCODE) { throw "build:web" }
Pop-Location
# zig (de pip) en el PATH para cargo-zigbuild.
$zig = python -c "import ziglang,os;print(os.path.dirname(ziglang.__file__))"
$env:PATH = "$zig;$env:PATH"
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "$root\target" }
$out = "$target\server-dist"
New-Item -ItemType Directory -Force $out | Out-Null
foreach ($pair in @(@("x86_64-unknown-linux-musl", "x86_64"), @("aarch64-unknown-linux-musl", "aarch64"))) {
  $t, $a = $pair
  Push-Location $root
  cargo zigbuild -p llmcc-server --release --target $t
  if ($LASTEXITCODE) { throw "cargo zigbuild $t" }
  Pop-Location
  $stage = "$out\stage-$a"
  Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
  New-Item -ItemType Directory -Force $stage | Out-Null
  Copy-Item "$target\$t\release\llmcc-server" $stage
  Copy-Item "$root\server\install.sh" $stage
  $tgz = "$out\llmcc-server-linux-$a.tar.gz"
  # El tar de Windows (bsdtar): el de Git Bash no entiende las rutas C:\.
  & "$env:SystemRoot\System32\tar.exe" -czf $tgz -C $stage llmcc-server install.sh
  if ($LASTEXITCODE) { throw "tar $a" }
  $h = (Get-FileHash $tgz -Algorithm SHA256).Hash.ToLower()
  "$h  llmcc-server-linux-$a.tar.gz" | Set-Content -NoNewline -Encoding ascii "$tgz.sha256"
  Remove-Item -Recurse -Force $stage
  Write-Host "OK $tgz"
}
