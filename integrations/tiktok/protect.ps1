# Called only over private pipes. Do not put input or output in diagnostics.
param([ValidateSet("seal","open")] [string]$Operation, [string]$Purpose)
$ErrorActionPreference='Stop'
try {
    if (![Console]::IsInputRedirected -or ![Console]::IsOutputRedirected) {exit 2}
    if ($PSVersionTable.PSEdition -eq 'Desktop') { Add-Type -AssemblyName System.Security }
    else { Add-Type -AssemblyName System.Security.Cryptography.ProtectedData }
    $bytes=[Convert]::FromBase64String([Console]::In.ReadToEnd())
    $entropy=[Text.Encoding]::UTF8.GetBytes("HooK Live TikTok v1/$Purpose")
    $scope=[Security.Cryptography.DataProtectionScope]::CurrentUser
    if ($Operation -eq 'seal') {
        $result=[Security.Cryptography.ProtectedData]::Protect($bytes,$entropy,$scope)
    } else {
        $result=[Security.Cryptography.ProtectedData]::Unprotect($bytes,$entropy,$scope)
    }
    [Console]::Out.Write([Convert]::ToBase64String($result))
} catch {exit 1}
