#requires -Version 5.1
[CmdletBinding()]
param([switch]$Initialize, [string]$Feed)
$ErrorActionPreference = 'Stop'
$public = Join-Path $PSScriptRoot 'update-public.hex'
$name = 'TongjiaIME.Feed.P256.v1'
if ($Initialize -and !(Test-Path -LiteralPath $public) -and ![Security.Cryptography.CngKey]::Exists($name)) {
    $options = [Security.Cryptography.CngKeyCreationParameters]::new()
    $options.ExportPolicy = [Security.Cryptography.CngExportPolicies]::None
    $options.KeyUsage = [Security.Cryptography.CngKeyUsages]::Signing
    $key = [Security.Cryptography.CngKey]::Create([Security.Cryptography.CngAlgorithm]::ECDsaP256,$name,$options)
} else {
    $key = [Security.Cryptography.CngKey]::Open($name)
}
function ConvertTo-TongjiaHex([byte[]]$Bytes) {
    [BitConverter]::ToString($Bytes).Replace('-','').ToLowerInvariant()
}
try {
    $hex = ConvertTo-TongjiaHex ($key.Export([Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob))
    if ($Initialize -and !(Test-Path -LiteralPath $public)) {
        [IO.File]::WriteAllText($public, $hex + [char]10, [Text.Encoding]::ASCII)
    }
    if ([IO.File]::ReadAllText($public).Trim() -cne $hex) {throw 'Update key mismatch'}
    if ($Initialize) { Write-Output 'Verified public key'; return }
    if (!$Feed) {throw 'Specify the update manifest'}
    $path = (Resolve-Path -LiteralPath $Feed).Path
    if ([IO.Path]::GetFileName($path) -ne 'windows-x64.json') {throw 'Invalid feed filename'}
    $data = [IO.File]::ReadAllBytes($path)
    $json = [Text.Encoding]::UTF8.GetString($data) | ConvertFrom-Json
    if ($json.product -ne 'tongjia-ime' -or $json.schema -ne 1 -or $data.Length -gt 32768) {throw 'Invalid feed'}
    $signer = [Security.Cryptography.ECDsaCng]::new($key)
    try {
        $signer.HashAlgorithm = [Security.Cryptography.CngAlgorithm]::Sha256
        $signature = $signer.SignData($data)
        if ($signature.Length -ne 64 -or !$signer.VerifyData($data,$signature)) {throw 'Signature verification failed'}
        [IO.File]::WriteAllText([IO.Path]::ChangeExtension($path, 'sig'), (ConvertTo-TongjiaHex $signature) + [char]10, [Text.Encoding]::ASCII)
        Write-Output 'Signed and verified Windows update manifest'
    } finally { $signer.Dispose() }
} finally { $key.Dispose() }
