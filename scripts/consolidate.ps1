# Daily memory consolidation entry point.
# Task Scheduler task "memory-consolidate" runs this daily at 03:30; it fires
# a one-shot omp session that executes the /memory-consolidate skill.

$ErrorActionPreference = "Continue"
$omp = "C:\Users\haxxor\prog\tools\oh-my-pi\bin\omp.exe"
$log = "C:\Users\haxxor\prog\code\daemon-holographic\consolidation.log"
$stamp = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")

Add-Content -Path $log -Value "[$stamp] daily consolidation run starting"
& $omp -p --no-session "Run the /memory-consolidate skill now: snapshot the store with holo stats, review key entities with holo probe, merge duplicate facts, adjust trust where warranted, and append a summary line to consolidation.log." *>> $log
Add-Content -Path $log -Value "[$stamp] run finished (exit $LASTEXITCODE)"