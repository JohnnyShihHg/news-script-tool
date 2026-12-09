# Cutter runtime (cutter-runtime-<version>.zip): embeddable Python + Pillow + ffmpeg for the cut page's
# "download cutter components" button. .github/workflows/cutter-runtime.yml runs this and attaches the zip
# to a release; it also runs locally for testing.
#
#   powershell -ExecutionPolicy Bypass -File tools\cutter-runtime\build.ps1 [-Version 1] [-Out dist]
#
# Same versions as the PC that runs the auto cutter (12/09): Python 3.14.8, Pillow 12.3.0, ffmpeg 7.1.1
# essentials (gyan.dev, with NVENC). To change them: edit the three numbers below, bump Version, and update
# RUNTIME_VERSION / RUNTIME_URL / RUNTIME_SHA256 in app/src-tauri/src/cutter.rs.
#
# Keep this file ASCII: Windows PowerShell 5.1 reads a script without a BOM in the system code page, and the
# first version (Chinese comments) failed to parse on the GitHub runner.
param(
    [string]$Version = '1',
    [string]$Out = (Join-Path $PSScriptRoot '..\..\dist'),
    [string]$Python = 'python'
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'   # the progress bar makes Invoke-WebRequest several times slower

$PyVer = '3.14.8'
$PillowVer = '12.3.0'
$FfVer = '7.1.1'

$work = Join-Path ([IO.Path]::GetTempPath()) "cutter-runtime-build-$Version"
if (Test-Path $work) { Remove-Item -Recurse -Force $work }
$stage = Join-Path $work 'stage'
$dl = Join-Path $work 'dl'
New-Item -ItemType Directory -Force (Join-Path $stage 'python'), (Join-Path $stage 'ffmpeg'), $dl | Out-Null

function Get-File($url, $name) {
    $to = Join-Path $dl $name
    Write-Host "download $url"
    Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $to
    Write-Host ("  {0:N1} MB  SHA256 {1}" -f ((Get-Item $to).Length / 1MB), (Get-FileHash -Algorithm SHA256 $to).Hash)
    return $to
}

# 1. Official embeddable Python (python.org)
$py = Get-File "https://www.python.org/ftp/python/$PyVer/python-$PyVer-embed-amd64.zip" 'python.zip'
Expand-Archive -LiteralPath $py -DestinationPath (Join-Path $stage 'python')

# 2. Pillow: the Windows wheel from PyPI, unpacked into Lib\site-packages (the app lists it in ._pth)
& $Python -m pip download "pillow==$PillowVer" --only-binary=:all: --no-deps `
    --platform win_amd64 --python-version 3.14 --implementation cp --abi cp314 -d $dl --quiet
if ($LASTEXITCODE -ne 0) { throw "Pillow download failed" }
$whl = Get-ChildItem $dl -Filter 'pillow-*.whl' | Select-Object -First 1
if (-not $whl) { throw "Pillow wheel not found" }
$whlZip = Join-Path $dl 'pillow.zip'
Copy-Item $whl.FullName $whlZip
Expand-Archive -LiteralPath $whlZip -DestinationPath (Join-Path $stage 'python\Lib\site-packages')

# 3. ffmpeg + ffprobe (gyan.dev essentials build, published on GyanD/codexffmpeg releases)
$ff = Get-File "https://github.com/GyanD/codexffmpeg/releases/download/$FfVer/ffmpeg-$FfVer-essentials_build.zip" 'ffmpeg.zip'
$ffDir = Join-Path $work 'ff'
Expand-Archive -LiteralPath $ff -DestinationPath $ffDir
$bin = Get-ChildItem $ffDir -Recurse -Filter 'ffmpeg.exe' | Select-Object -First 1
if (-not $bin) { throw "no ffmpeg.exe in the ffmpeg zip" }
Copy-Item (Join-Path $bin.DirectoryName 'ffmpeg.exe'), (Join-Path $bin.DirectoryName 'ffprobe.exe') (Join-Path $stage 'ffmpeg')
$lic = Get-ChildItem $ffDir -Recurse -Filter 'LICENSE*' | Select-Object -First 1
if ($lic) { Copy-Item $lic.FullName (Join-Path $stage 'ffmpeg\LICENSE.txt') }

@"
News script tool - cutter runtime $Version (for the auto cutter; the app's own private copy, the system is not touched)

- Python $PyVer embeddable: https://www.python.org/ (license: python\LICENSE.txt)
- Pillow ${PillowVer}: https://python-pillow.org/ (license: python\Lib\site-packages\pillow-*.dist-info)
- FFmpeg $FfVer essentials (gyan.dev build, GPL): https://www.gyan.dev/ffmpeg/builds/
  source: https://ffmpeg.org/download.html (license: ffmpeg\LICENSE.txt)
"@ | Set-Content -Encoding ascii (Join-Path $stage 'README.txt')

Get-ChildItem $stage -Recurse -Directory -Filter '__pycache__' | Remove-Item -Recurse -Force

# 4. Zip with the built-in tar (-a picks zip from the extension); much faster than Compress-Archive
New-Item -ItemType Directory -Force $Out | Out-Null
$zip = Join-Path (Resolve-Path $Out) "cutter-runtime-$Version.zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
& tar.exe -a -c -f $zip -C $stage python ffmpeg README.txt
if ($LASTEXITCODE -ne 0) { throw "zip failed" }
Write-Host ("done: {0}  {1:N1} MB" -f $zip, ((Get-Item $zip).Length / 1MB))
Write-Host ("SHA256 {0}" -f (Get-FileHash -Algorithm SHA256 $zip).Hash.ToLower())
Remove-Item -Recurse -Force $work
