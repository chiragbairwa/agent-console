# Build the x64 installer with WiX 3 and smoke-test its extracted binary.
param(
    [Parameter(Mandatory)][string] $Binary,
    [Parameter(Mandatory)][string] $Version,
    [Parameter(Mandatory)][string] $OutDir
)

$ErrorActionPreference = 'Stop'
$wixRoot = $env:WIX
if (-not $wixRoot -and ${env:ProgramFiles(x86)}) {
    $wixRoot = Join-Path ${env:ProgramFiles(x86)} 'WiX Toolset v3.14'
}
if (-not $wixRoot) { throw 'WiX Toolset 3 is required. Set WIX to its installation directory.' }
$candle = Join-Path $wixRoot 'bin/candle.exe'
$light = Join-Path $wixRoot 'bin/light.exe'
if (-not (Test-Path -LiteralPath $candle -PathType Leaf) -or
    -not (Test-Path -LiteralPath $light -PathType Leaf)) {
    throw "WiX Toolset 3 candle.exe and light.exe are required under '$wixRoot\bin'."
}

$binaryPath = (Resolve-Path -LiteralPath $Binary).Path
$outPath = (New-Item -ItemType Directory -Force -Path $OutDir).FullName
$msi = Join-Path $outPath "AgentConsole-${Version}-windows-x64.msi"
$work = (New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid()))).FullName
try {
    $obj = Join-Path $work 'agent-console.wixobj'
    & $candle -nologo -arch x64 "-dVersion=$Version" "-dBinaryPath=$binaryPath" `
        -out $obj (Join-Path $PSScriptRoot 'agent-console.wxs')
    if ($LASTEXITCODE -ne 0) { throw "candle.exe exited with $LASTEXITCODE" }
    & $light -nologo -out $msi $obj
    if ($LASTEXITCODE -ne 0) { throw "light.exe exited with $LASTEXITCODE" }

    $unpacked = Join-Path $work 'unpacked'
    $log = Join-Path $work 'msiexec.log'
    $process = Start-Process msiexec.exe -ArgumentList "/a `"$msi`" /qn /L*v `"$log`" TARGETDIR=`"$unpacked`"" -Wait -PassThru
    if ($process.ExitCode -ne 0) {
        Get-Content -LiteralPath $log -Tail 80
        throw "msiexec administrative extraction exited with $($process.ExitCode)"
    }
    $packaged = @(Get-ChildItem -LiteralPath $unpacked -Filter 'agent-console-desktop.exe' -Recurse -File)
    if ($packaged.Count -ne 1 -or
        (Get-FileHash -LiteralPath $packaged[0].FullName).Hash -ne (Get-FileHash -LiteralPath $binaryPath).Hash) {
        throw 'The MSI must contain one unchanged agent-console-desktop.exe.'
    }
    $helpText = & $packaged[0].FullName --help
    if ($LASTEXITCODE -ne 0 -or -not ($helpText -match '^Usage:')) {
        throw 'The packaged executable did not print CLI usage.'
    }
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force
}
