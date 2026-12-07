# UI slice u4, what a screen reader gets. The checks are in access.body.ps1, run here in a process of its own with
# a time limit: a call into another process's window can wait for ever, and then this says where instead of hanging.
$tsv = Join-Path $Out 'access.tsv'; Remove-Item $tsv -ErrorAction SilentlyContinue
$body = Start-Process (Get-Process -Id $PID).Path -ArgumentList '-NoProfile', '-File', (Join-Path $PSScriptRoot 'access.body.ps1') -NoNewWindow -PassThru; $null = $body.Handle   # so the exit code can be read
$done = $body.WaitForExit(240000)
if (-not $done) { try { $body.Kill() } catch {} }
if (Test-Path $tsv) { Get-Content $tsv | ForEach-Object { $c = $_ -split "`t", 4; $Results.Add([pscustomobject]@{ Id = $c[1]; Ok = $c[0] -eq 'ok'; What = $c[2]; Evidence = $c[3] }) } }
Check 'u4.0' ($done -and $body.ExitCode -eq 0 -and (Test-Path $tsv)) 'the screen reader checks ran to their end within 4 minutes' "ended in time: $done; exit code: $(if ($done) { $body.ExitCode }); the last '..' line above says how far it got"
