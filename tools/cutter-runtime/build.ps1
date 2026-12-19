# Cutter runtime (cutter-runtime-<version>.zip): embeddable Python + pinned OCR/DSP/VAD libs + ffmpeg + Silero VAD
# for the cut page's "download cutter components" button. .github/workflows/cutter-runtime.yml runs this and
# attaches the zip to a release; it also runs locally for testing.
#
#   powershell -ExecutionPolicy Bypass -File tools\cutter-runtime\build.ps1 [-Version 2] [-Out dist]
#
# Keep this file pure ASCII (no BOM, no non-ASCII chars): Windows PowerShell 5.1 reads a script without a BOM
# in the system code page, and non-ASCII comments previously failed to parse on GitHub runners.
param(
    [string]$Version = '2',
    [string]$Out = (Join-Path $PSScriptRoot '..\..\dist'),
    [string]$Python = 'python'
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'   # the progress bar makes Invoke-WebRequest several times slower

$PyVer = '3.14.8'
$PyShort = '3.14'
$PyTag = '314'
$FfVer = '7.1.1'
$SileroVer = 'v6.3'
$SileroUrl = "https://github.com/snakers4/silero-vad/raw/$SileroVer/src/silero_vad/data/silero_vad.onnx"
$SileroSha256 = 'f6f4407b41e05e277e7f5cfd9b9ae957b1dfe763c6076a934734c0b448e09b31'

# Every direct and transitive wheel pinned explicitly (win_amd64, cp314/abi3/any, zero torch/torchaudio).
$PinnedPackages = @(
    @{ Spec = 'pillow==13.0.0';               License = 'MIT-CMU' }
    @{ Spec = 'numpy==2.5.5';                 License = 'BSD-3-Clause AND 0BSD AND MIT AND Zlib AND CC0-1.0' }
    @{ Spec = 'rapidfuzz==4.0.1';             License = 'MIT' }
    @{ Spec = 'onnxruntime==1.32.0';          License = 'MIT' }
    @{ Spec = 'rapidocr-onnxruntime==1.2.3';  License = 'Apache-2.0' }
    @{ Spec = 'opencv-python==5.1.0.95';      License = 'Apache-2.0' }
    @{ Spec = 'pyclipper==1.4.0';             License = 'MIT' }
    @{ Spec = 'shapely==2.2.0';               License = 'BSD-3-Clause' }
    @{ Spec = 'PyYAML==6.0.5';                License = 'MIT' }
    @{ Spec = 'six==1.17.0';                  License = 'MIT' }
    @{ Spec = 'protobuf==7.37.1';             License = 'BSD-3-Clause' }
    @{ Spec = 'flatbuffers==26.12.11';        License = 'Apache-2.0' }
    @{ Spec = 'packaging==26.4';              License = 'Apache-2.0 OR BSD-2-Clause' }
)

function Resolve-HostPython([string]$Requested) {
    if ($Requested -ne 'python') { return @{ Exe = $Requested; Args = @() } }
    $cmd = Get-Command python -ErrorAction SilentlyContinue
    if ($cmd -and $cmd.Source -notmatch '\\Microsoft\\WindowsApps\\python\.exe$') {
        return @{ Exe = $cmd.Source; Args = @() }
    }
    $localPy = Get-ChildItem "$env:LOCALAPPDATA\Python\pythoncore-*\python.exe" -ErrorAction SilentlyContinue |
        Sort-Object FullName -Descending | Select-Object -First 1
    if ($localPy) { return @{ Exe = $localPy.FullName; Args = @() } }
    $pyLauncher = Get-Command py -ErrorAction SilentlyContinue
    if ($pyLauncher) { return @{ Exe = $pyLauncher.Source; Args = @('-3') } }
    throw 'Could not find a host Python with pip to download wheels.'
}

$hostPy = Resolve-HostPython $Python
$hostPyExe = $hostPy.Exe
$hostPyArgs = $hostPy.Args

$work = Join-Path ([IO.Path]::GetTempPath()) "cutter-runtime-build-$Version"
if (Test-Path $work) { Remove-Item -Recurse -Force $work }
$stage = Join-Path $work 'stage'
$dl = Join-Path $work 'dl'
$whlDir = Join-Path $dl 'wheels'
New-Item -ItemType Directory -Force (Join-Path $stage 'python'), (Join-Path $stage 'ffmpeg'), (Join-Path $stage 'models'), $whlDir | Out-Null

function Get-File($url, $name) {
    $to = Join-Path $dl $name
    Write-Host "download $url"
    Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $to
    Write-Host ("  {0:N1} MB  SHA256 {1}" -f ((Get-Item $to).Length / 1MB), (Get-FileHash -Algorithm SHA256 $to).Hash.ToLower())
    return $to
}

# 1. Official embeddable Python (python.org)
$py = Get-File "https://www.python.org/ftp/python/$PyVer/python-$PyVer-embed-amd64.zip" 'python.zip'
Expand-Archive -LiteralPath $py -DestinationPath (Join-Path $stage 'python')

# Update pythonXY._pth with Lib\site-packages (without import site, matching cutter.rs::pth_content)
$pth = Get-ChildItem (Join-Path $stage 'python') -Filter '*._pth' | Select-Object -First 1
if (-not $pth) { throw 'Embeddable Python archive is missing *._pth' }
$pthLines = @(
    "python$PyTag.zip",
    '.',
    'Lib\site-packages'
)
Set-Content -Encoding ascii -Path $pth.FullName -Value $pthLines

# 2. Pinned Windows wheels from PyPI, unpacked into Lib\site-packages
$sitePackages = Join-Path $stage 'python\Lib\site-packages'
New-Item -ItemType Directory -Force $sitePackages | Out-Null
$specs = @($PinnedPackages | ForEach-Object { $_.Spec })
Write-Host ("download {0} pinned wheels (Python {1}, win_amd64)" -f $specs.Count, $PyShort)
& $hostPyExe @hostPyArgs -m pip download @specs --only-binary=:all: --no-deps `
    --platform win_amd64 --python-version $PyShort -d $whlDir --quiet
if ($LASTEXITCODE -ne 0) { throw 'Wheel download failed' }

$wheels = @(Get-ChildItem $whlDir -Filter '*.whl' | Sort-Object Name)
if ($wheels.Count -ne $PinnedPackages.Count) {
    throw ("Expected {0} wheels, found {1}" -f $PinnedPackages.Count, $wheels.Count)
}
foreach ($whl in $wheels) {
    if ($whl.Name -match '^(torch|torchaudio)-') {
        throw "Forbidden wheel detected: $($whl.Name)"
    }
    $whlZip = Join-Path $dl ($whl.BaseName + '.zip')
    Copy-Item $whl.FullName $whlZip
    Expand-Archive -LiteralPath $whlZip -DestinationPath $sitePackages -Force
    foreach ($dataDir in Get-ChildItem $sitePackages -Directory -Filter '*.data') {
        foreach ($sub in @('purelib', 'platlib')) {
            $subPath = Join-Path $dataDir.FullName $sub
            if (Test-Path $subPath) {
                Copy-Item -Path (Join-Path $subPath '*') -Destination $sitePackages -Recurse -Force
            }
        }
        Remove-Item -Recurse -Force $dataDir.FullName
    }
}
if ((Test-Path (Join-Path $sitePackages 'torch')) -or (Test-Path (Join-Path $sitePackages 'torchaudio'))) {
    throw 'Forbidden torch/torchaudio directory found in site-packages'
}

# 3. ffmpeg + ffprobe (gyan.dev essentials build, published on GyanD/codexffmpeg releases)
$ff = Get-File "https://github.com/GyanD/codexffmpeg/releases/download/$FfVer/ffmpeg-$FfVer-essentials_build.zip" 'ffmpeg.zip'
$ffDir = Join-Path $work 'ff'
Expand-Archive -LiteralPath $ff -DestinationPath $ffDir
$bin = Get-ChildItem $ffDir -Recurse -Filter 'ffmpeg.exe' | Select-Object -First 1
if (-not $bin) { throw 'no ffmpeg.exe in the ffmpeg zip' }
Copy-Item (Join-Path $bin.DirectoryName 'ffmpeg.exe'), (Join-Path $bin.DirectoryName 'ffprobe.exe') (Join-Path $stage 'ffmpeg')
$lic = Get-ChildItem $ffDir -Recurse -Filter 'LICENSE*' | Select-Object -First 1
if ($lic) { Copy-Item $lic.FullName (Join-Path $stage 'ffmpeg\LICENSE.txt') }

# 4. Silero VAD ONNX model (MIT license)
$vadDl = Get-File $SileroUrl 'silero_vad.onnx'
$vadHash = (Get-FileHash -Algorithm SHA256 $vadDl).Hash.ToLower()
if ($vadHash -ne $SileroSha256) {
    throw "silero_vad.onnx SHA256 mismatch: expected $SileroSha256, got $vadHash"
}
$vadStage = Join-Path $stage 'models\silero_vad.onnx'
Copy-Item $vadDl $vadStage

# 5. Smoke-test unpacked embeddable Python + ONNX Silero VAD before packaging
Write-Host 'smoke-test unpacked python.exe + silero_vad.onnx'
$stagePy = Join-Path $stage 'python\python.exe'
$smokeCode = @"
import PIL, numpy, rapidfuzz, onnxruntime, rapidocr_onnxruntime
s = onnxruntime.InferenceSession(r'$vadStage', providers=['CPUExecutionProvider'])
print('smoke OK:', PIL.__version__, numpy.__version__, rapidfuzz.__version__, onnxruntime.__version__, 'inputs:', len(s.get_inputs()))
"@
& $stagePy -X utf8 -c $smokeCode
if ($LASTEXITCODE -ne 0) { throw "Smoke test failed with exit code $LASTEXITCODE" }

# Strip __pycache__ after smoke test so the archive stays clean
Get-ChildItem $stage -Recurse -Directory -Filter '__pycache__' | Remove-Item -Recurse -Force

# 6. README.txt (pure ASCII)
$pkgLines = @($PinnedPackages | ForEach-Object { "- $($_.Spec) (license: $($_.License); see python\Lib\site-packages\*.dist-info)" })
$readmeLines = @(
    "News script tool - cutter runtime $Version (for the auto cutter; the app's own private copy, the system is not touched)"
    ''
    "- Python $PyVer embeddable: https://www.python.org/ (license: python\LICENSE.txt)"
    "- FFmpeg $FfVer essentials (gyan.dev build, GPL): https://www.gyan.dev/ffmpeg/builds/"
    '  source: https://ffmpeg.org/download.html (license: ffmpeg\LICENSE.txt)'
    "- Silero VAD $SileroVer (models\silero_vad.onnx): https://github.com/snakers4/silero-vad (license: MIT)"
    ''
    'Python packages (python\Lib\site-packages):'
) + $pkgLines
Set-Content -Encoding ascii -Path (Join-Path $stage 'README.txt') -Value $readmeLines

# 7. Zip with the built-in tar (-a picks zip from the extension); much faster than Compress-Archive
New-Item -ItemType Directory -Force $Out | Out-Null
$zip = Join-Path (Resolve-Path $Out) "cutter-runtime-$Version.zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
& tar.exe -a -c -f $zip -C $stage python ffmpeg models README.txt
if ($LASTEXITCODE -ne 0) { throw 'zip failed' }
$zipLen = (Get-Item $zip).Length
$zipSha = (Get-FileHash -Algorithm SHA256 $zip).Hash.ToLower()
Write-Host ("done: {0}  {1} bytes ({2:N2} MB)" -f $zip, $zipLen, ($zipLen / 1MB))
Write-Host ("SHA256 {0}" -f $zipSha)
Remove-Item -Recurse -Force $work
