# Daily memory consolidation entry point.
# Task Scheduler task "memory-consolidate" runs this daily at 03:30.
# Fires consolidate-run.cmd (batch wrapper: omp one-shot with cmd-native
# redirection) so the exit code stays readable and consolidation.log stays
# free for in-session appends by the consolidation agent.

$ErrorActionPreference = "Continue"
$proj = "C:\Users\haxxor\prog\code\daemon-holographic"
$log = Join-Path $proj "consolidation.log"
$utf8 = New-Object System.Text.UTF8Encoding($false)

[System.IO.File]::AppendAllText($log, "[$((Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ'))] daily consolidation run starting`n", $utf8)

$p = Start-Process -FilePath (Join-Path $PSScriptRoot "consolidate-run.cmd") -WindowStyle Hidden -PassThru
$p.WaitForExit()

[System.IO.File]::AppendAllText($log, "[$((Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ'))] run finished (exit $($p.ExitCode))`n", $utf8)