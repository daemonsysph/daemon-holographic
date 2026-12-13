# Nightly-ish backup of the holo memory DB: consistent snapshot via
# `holo backup` (VACUUM INTO), keeping the 8 most recent copies.
$proj = 'C:\Users\haxxor\prog\code\daemon-holographic'
$dir = Join-Path $proj 'backups'
New-Item -ItemType Directory -Force -Path $dir | Out-Null
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
& "$proj\target\release\holo.exe" --db "$proj\daemon-holographic.db" backup "$dir\daemon-holographic-$stamp.db"
Get-ChildItem $dir -Filter 'daemon-holographic-*.db' |
  Sort-Object Name -Descending | Select-Object -Skip 8 | Remove-Item