#requires -Version 5.1
# Build-time only. The upstream wheel is a ZIP containing the native x64 C API.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression.FileSystem
$root = Split-Path $PSScriptRoot
$out = Join-Path $root 'data\reranker'
$archive = Join-Path $root 'target\lightgbm-4.6.0-win_amd64.zip'
$sha = '37089ee95664b6550a7189d887dbf098e3eadab03537e411f52c63c121e3ba4b'
$url = 'https://files.pythonhosted.org/packages/5e/23/f8b28ca248bb629b9e08f877dd2965d1994e1674a03d67cd10c5246da248/lightgbm-4.6.0-py3-none-win_amd64.whl'
New-Item -ItemType Directory -Force -Path (Split-Path $archive), $out | Out-Null
if (!(Test-Path -LiteralPath $archive)) {
    Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $archive
}
if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ne $sha) {
    throw "Unexpected LightGBM archive hash at $archive"
}
$zip = [IO.Compression.ZipFile]::OpenRead($archive)
try {
    $files = @{
        'lightgbm/bin/lib_lightgbm.dll' = 'lib_lightgbm.dll'
        'lightgbm-4.6.0.dist-info/licenses/LICENSE' = 'LightGBM-LICENSE.txt'
    }
    foreach ($key in $files.Keys) {
        [IO.Compression.ZipFileExtensions]::ExtractToFile($zip.GetEntry($key), (Join-Path $out $files[$key]), $true)
    }
} finally {
    $zip.Dispose()
}
