# 剪輯元件（cutter-runtime-<版本>.zip）：精簡版 Python＋Pillow＋ffmpeg，給 App 剪輯頁「下載剪輯元件」用。
# GitHub 的 cutter-runtime.yml 跑這支、把 zip 掛到 release；本機也可以跑來測試。
#
#   powershell -ExecutionPolicy Bypass -File tools\cutter-runtime\build.ps1 [-Version 1] [-Out dist]
#
# 版本跟 12/09 那台實際跑自動剪輯的一致：Python 3.14.8、Pillow 12.3.0、ffmpeg 7.1.1 essentials（gyan.dev，有 NVENC）。
# 換版本時：改下面三個數字、Version 加一、App 的 cutter.rs RUNTIME_VERSION／URL／SHA256 一起改。
param(
    [string]$Version = '1',
    [string]$Out = (Join-Path $PSScriptRoot '..\..\dist'),
    [string]$Python = 'python'
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'   # Invoke-WebRequest 的進度條會讓下載慢好幾倍

$PyVer = '3.14.8'
$PillowVer = '12.3.0'
$FfVer = '7.1.1'

$work = Join-Path ([IO.Path]::GetTempPath()) "cutter-runtime-build-$Version"
if (Test-Path $work) { Remove-Item -Recurse -Force $work }
$stage = Join-Path $work 'stage'
New-Item -ItemType Directory -Force (Join-Path $stage 'python'), (Join-Path $stage 'ffmpeg'), (Join-Path $work 'dl') | Out-Null
$dl = Join-Path $work 'dl'

function Get-File($url, $name) {
    $to = Join-Path $dl $name
    Write-Host "下載 $url"
    Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $to
    Write-Host ("  {0:N1} MB  SHA256 {1}" -f ((Get-Item $to).Length / 1MB), (Get-FileHash -Algorithm SHA256 $to).Hash)
    return $to
}

# 1. Python 官方嵌入版（python.org）
$py = Get-File "https://www.python.org/ftp/python/$PyVer/python-$PyVer-embed-amd64.zip" 'python.zip'
Expand-Archive -LiteralPath $py -DestinationPath (Join-Path $stage 'python')

# 2. Pillow（PyPI 的 Windows 版 wheel，解開放進 Lib\site-packages；App 會把它寫進 ._pth）
& $Python -m pip download "pillow==$PillowVer" --only-binary=:all: --no-deps `
    --platform win_amd64 --python-version 3.14 --implementation cp --abi cp314 -d $dl --quiet
if ($LASTEXITCODE -ne 0) { throw "下載 Pillow 失敗" }
$whl = Get-ChildItem $dl -Filter 'pillow-*.whl' | Select-Object -First 1
if (-not $whl) { throw "找不到 Pillow wheel" }
$whlZip = Join-Path $dl 'pillow.zip'
Copy-Item $whl.FullName $whlZip
Expand-Archive -LiteralPath $whlZip -DestinationPath (Join-Path $stage 'python\Lib\site-packages')

# 3. ffmpeg、ffprobe（gyan.dev 的 essentials 版，放在 GyanD/codexffmpeg 的 GitHub release）
$ff = Get-File "https://github.com/GyanD/codexffmpeg/releases/download/$FfVer/ffmpeg-$FfVer-essentials_build.zip" 'ffmpeg.zip'
$ffDir = Join-Path $work 'ff'
Expand-Archive -LiteralPath $ff -DestinationPath $ffDir
$bin = Get-ChildItem $ffDir -Recurse -Filter 'ffmpeg.exe' | Select-Object -First 1
if (-not $bin) { throw "ffmpeg 壓縮檔裡沒有 ffmpeg.exe" }
Copy-Item (Join-Path $bin.DirectoryName 'ffmpeg.exe'), (Join-Path $bin.DirectoryName 'ffprobe.exe') (Join-Path $stage 'ffmpeg')
$lic = Get-ChildItem $ffDir -Recurse -Filter 'LICENSE*' | Select-Object -First 1
if ($lic) { Copy-Item $lic.FullName (Join-Path $stage 'ffmpeg\LICENSE.txt') }

@"
新聞文稿整理工具的剪輯元件 $Version（自動剪輯用，App 自己的私有一份，不動系統）

- Python $PyVer 嵌入版：https://www.python.org/（授權見 python\LICENSE.txt）
- Pillow $PillowVer：https://python-pillow.org/（授權見 python\Lib\site-packages\pillow-*.dist-info）
- FFmpeg $FfVer essentials（gyan.dev 編譯，GPL）：https://www.gyan.dev/ffmpeg/builds/
  原始碼：https://ffmpeg.org/download.html （授權見 ffmpeg\LICENSE.txt）
"@ | Set-Content -Encoding utf8 (Join-Path $stage 'README.txt')

Get-ChildItem $stage -Recurse -Directory -Filter '__pycache__' | Remove-Item -Recurse -Force

# 4. 打包：Windows 內建 tar（-a 依副檔名做 zip），比 Compress-Archive 快很多
New-Item -ItemType Directory -Force $Out | Out-Null
$zip = Join-Path (Resolve-Path $Out) "cutter-runtime-$Version.zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
& tar.exe -a -c -f $zip -C $stage python ffmpeg README.txt
if ($LASTEXITCODE -ne 0) { throw "打包失敗" }
Write-Host ("完成：{0}  {1:N1} MB" -f $zip, ((Get-Item $zip).Length / 1MB))
Write-Host ("SHA256 {0}" -f (Get-FileHash -Algorithm SHA256 $zip).Hash.ToLower())
Remove-Item -Recurse -Force $work
