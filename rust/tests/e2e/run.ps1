# Runs every end-to-end script (sNN-*.ps1, in order) against the release build, and fails if any check failed.
# For a CI runner or a VM only: the C# build writes to the real %AppData%\HdrSwitch.
$ErrorActionPreference = 'Stop'
if (-not $env:CI -and -not $env:DS_E2E_ANYWAY) { throw 'These scripts start the C# build, which uses the real %AppData%\HdrSwitch. Run them on CI or in a VM (or set DS_E2E_ANYWAY=1 there).' }
. (Join-Path $PSScriptRoot 'lib.ps1')
try {
    foreach ($s in Get-ChildItem $PSScriptRoot -Filter 's*-*.ps1' | Sort-Object Name) {
        Write-Host ""; Write-Host "== $($s.Name)"
        Stop-AllCopies
        try { . $s.FullName } catch { Check "$($s.BaseName)" $false 'the script ran to its end' "$_ $($_.ScriptStackTrace)" }
    }
} finally {
    Stop-AllCopies
    Save-Results 'results'
}
$failed = @($Results | Where-Object { -not $_.Ok })
Write-Host ""; Write-Host "$($Results.Count - $failed.Count) checks passed, $($failed.Count) failed."
if ($failed.Count) { exit 1 }
