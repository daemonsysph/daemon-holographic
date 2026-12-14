@echo off
rem One-shot runner for the daily memory-consolidate task (called by
rem consolidate.ps1). Batch wrapper so cmd's native redirection keeps the
rem exit code readable and consolidation.log free for in-session appends.
"C:\Users\haxxor\prog\tools\oh-my-pi-holo\bin\omp-holo.exe" -p --no-session "Run the /memory-consolidate skill now: snapshot the store with holo stats, review key entities with holo probe, merge duplicate facts, adjust trust where warranted, and append a summary line to consolidation.log (use -Encoding UTF8)." > "C:\Users\haxxor\prog\code\daemon-holographic\consolidation-run.log" 2> "C:\Users\haxxor\prog\code\daemon-holographic\consolidation-run-err.log"