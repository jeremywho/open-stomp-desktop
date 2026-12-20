param(
    [string]$OutDir = "$PSScriptRoot\..\build\fw_dll",
    [string]$Clang = '',
    [string]$ClangPP = ''
)
$ErrorActionPreference = 'Stop'

# Locate MSVC & Windows SDK include/lib paths via vswhere
$vswhere = 'C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe'
if (-not (Test-Path $vswhere)) {
    throw "vswhere.exe not found. Install Visual Studio (or Build Tools) with Desktop development with C++."
}
$vsPath  = & $vswhere -latest -property installationPath
if (-not $vsPath) { throw "Visual Studio with C++ Build Tools not found." }
$vcvars  = Join-Path $vsPath 'VC\Auxiliary\Build\vcvars64.bat'

$repoRoot = (Resolve-Path "$PSScriptRoot\..").Path
$fwDir    = Join-Path $repoRoot 'third_party\open-stomp-firmware\firmware'
if (-not (Test-Path (Join-Path $fwDir 'version.mk'))) {
    throw "Open Stomp firmware not found at $fwDir. Clone https://github.com/JackMechem/open-stomp-firmware into third_party\open-stomp-firmware first."
}

function Find-Clang([string]$explicit, [string]$envVar, [string]$exeName) {
    if ($explicit) {
        if (-not (Test-Path $explicit)) { throw "$exeName not found at $explicit" }
        return $explicit
    }
    $fromEnv = [Environment]::GetEnvironmentVariable($envVar)
    if ($fromEnv -and (Test-Path $fromEnv)) { return $fromEnv }
    $cmd = Get-Command $exeName -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $candidates = @(
        (Join-Path $vsPath "VC\Tools\Llvm\x64\bin\$exeName"),
        "C:\Program Files\LLVM\bin\$exeName"
    )
    if ($env:EMSDK) {
        $candidates += (Join-Path $env:EMSDK "upstream\bin\$exeName")
    }
    $candidates += (Join-Path (Split-Path $repoRoot -Parent) "emsdk\upstream\bin\$exeName")
    foreach ($c in $candidates) {
        if (Test-Path $c) { return $c }
    }
    throw "$exeName not found. Install LLVM/Clang (e.g. winget install LLVM.LLVM or Visual Studio C++ Clang tools) or pass -Clang <path>."
}

$clang   = Find-Clang $Clang 'CLANG' 'clang.exe'
$clangpp = if ($ClangPP) {
    Find-Clang $ClangPP 'CLANGPP' 'clang++.exe'
} else {
    $sibling = Join-Path (Split-Path $clang -Parent) 'clang++.exe'
    if (Test-Path $sibling) { $sibling } else { Find-Clang '' 'CLANGPP' 'clang++.exe' }
}

# Capture vcvars64 environment into current PowerShell session
$envDump = cmd /c "`"$vcvars`" >nul 2>&1 && set"
foreach ($line in $envDump) {
    if ($line -match '^([^=]+)=(.*)$') {
        Set-Item -Path "Env:$($Matches[1])" -Value $Matches[2]
    }
}

$objDir   = Join-Path $OutDir 'obj'
New-Item -ItemType Directory -Force -Path $objDir | Out-Null

# Read version.mk
$verText = Get-Content (Join-Path $fwDir 'version.mk') -Raw
$version = ([regex]::Match($verText, 'VERSION\s*=\s*([^\s]+)')).Groups[1].Value
$build   = ([regex]::Match($verText, 'BUILD\s*=\s*(\d+)')).Groups[1].Value
$vparts  = $version.Split('.')
$major   = $vparts[0]; $minor = $vparts[1]; $patch = $vparts[2]
Write-Host "Building openstomp_fw.dll for Open Stomp $version (build $build)..."

$verFlags = @(
    "-DFW_VERSION=`"$version`"",
    "-DFW_VER_MAJOR=$major",
    "-DFW_VER_MINOR=$minor",
    "-DFW_VER_PATCH=$patch",
    "-DFW_BUILD=${build}u"
)

$dspInc = @(
    "-I$fwDir\dsp",
    "-I$fwDir\third_party\CMSIS-DSP\Include",
    "-I$fwDir\third_party\CMSIS-DSP\PrivateInclude",
    "-I$fwDir\third_party\DaisySP\Source",
    "-I$fwDir\third_party\DaisySP\Source\Utility"
)

$fwFlags = @(
    '--target=x86_64-pc-windows-msvc',
    '-O2', '-DOS_SIM', '-D_CRT_SECURE_NO_WARNINGS',
    '-Wno-unused-parameter', '-Wno-unknown-attributes', '-Wno-deprecated-declarations',
    "-I$PSScriptRoot\native_inc",
    "-I$PSScriptRoot",
    "-I$fwDir\include",
    "-I$fwDir\drivers",
    "-I$fwDir\dsp",
    "-I$fwDir\usb",
    "-I$fwDir\ui",
    "-I$fwDir\third_party\tinyusb\src",
    "-I$fwDir\third_party\CMSIS-Core\Include"
) + $dspInc + $verFlags

$dspFlags = @(
    '--target=x86_64-pc-windows-msvc',
    '-O2', '-D__GNUC_PYTHON__', '-DARM_MATH_LOOPUNROLL', '-D_CRT_SECURE_NO_WARNINGS',
    '-fno-math-errno', '-w'
) + $dspInc

$objs = New-Object System.Collections.Generic.List[string]

function Compile-Unit([string]$compiler, [string[]]$flags, [string]$src, [string]$tag) {
    $obj = Join-Path $objDir "$tag.obj"
    $objs.Add($obj)
    Write-Host "  CC $tag"
    & $compiler @flags -c $src -o $obj
    if ($LASTEXITCODE -ne 0) { throw "Failed compiling $src" }
}

# Sequential compile (single-core friendly, ~5 seconds total)
Compile-Unit $clang $fwFlags (Join-Path $PSScriptRoot 'native_sim_main.c') 'native_sim_main'
Compile-Unit $clang $fwFlags (Join-Path $PSScriptRoot 'native_sim.c')      'native_sim'

foreach ($f in @('ui\ui.c', 'ui\tuner_ui.c', 'drivers\lcd_text.c', 'drivers\presets.c', 'drivers\slots.c')) {
    Compile-Unit $clang $fwFlags (Join-Path $fwDir $f) ([System.IO.Path]::GetFileNameWithoutExtension($f))
}

$cm = 'third_party\CMSIS-DSP\Source\FilteringFunctions'
foreach ($f in @(
    'dsp\looper.c', 'dsp\drums.c',
    "$cm\arm_fir_interpolate_f32.c", "$cm\arm_fir_interpolate_init_f32.c",
    "$cm\arm_fir_decimate_f32.c",    "$cm\arm_fir_decimate_init_f32.c",
    "$cm\arm_biquad_cascade_df2T_f32.c", "$cm\arm_biquad_cascade_df2T_init_f32.c"
)) {
    Compile-Unit $clang $dspFlags (Join-Path $fwDir $f) ([System.IO.Path]::GetFileNameWithoutExtension($f))
}

$cppFlags = $dspFlags + @('-std=c++17', '-fno-exceptions', '-fno-rtti')
foreach ($f in @(
    'dsp\os_dsp.cpp', 'dsp\fx_host_builtin.cpp', 'dsp\tuner.cpp',
    'dsp\nam_a2.cpp', 'dsp\ir_conv.cpp', 'dsp\nam_light.cpp',
    'third_party\DaisySP\Source\Utility\dcblock.cpp'
)) {
    Compile-Unit $clangpp $cppFlags (Join-Path $fwDir $f) ([System.IO.Path]::GetFileNameWithoutExtension($f))
}

$dllOut = Join-Path $OutDir 'openstomp_fw.dll'
Write-Host "  LINK $dllOut"
& link.exe /NOLOGO /DLL /OUT:$dllOut @($objs.ToArray()) msvcrt.lib ucrt.lib vcruntime.lib kernel32.lib
if ($LASTEXITCODE -ne 0) { throw "Failed linking $dllOut" }

$item = Get-Item $dllOut
Write-Host "Built $($item.FullName) ($([Math]::Round($item.Length / 1024.0, 1)) KB)"
