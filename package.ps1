# The remapping keeps this PC's user and folder names out of the released binary.
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$cargo = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$env:USERPROFILE\.cargo" }
$rust = rustc --print sysroot
$env:CARGO_ENCODED_RUSTFLAGS = "--remap-path-prefix=$PSScriptRoot=vitals", "--remap-path-prefix=$cargo=cargo", "--remap-path-prefix=$rust=rust", '-Clink-arg=/PDBALTPATH:%_PDB%' -join [char]0x1f
cargo build --release --locked --target-dir target\package
if ($LASTEXITCODE) { exit 1 }
$version = (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).packages.Where({ $_.name -eq 'vitals-asi' }).version
New-Item -ItemType Directory -Force dist\mods | Out-Null
Copy-Item target\package\release\VItals.dll dist\mods\VItals.asi
Copy-Item README.md, LICENSE dist
Compress-Archive -Force dist\mods, dist\README.md, dist\LICENSE "dist\VItals-$version.zip"
"dist\VItals-$version.zip"
