# Launches a GUI executable, waits for it to settle, then reports RAM and idle CPU.
# Usage: .\measure-gui.ps1 -Exe path\to\app.exe [-SettleSeconds 4] [-IdleSeconds 5]
param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [int]$SettleSeconds = 4,
    [int]$IdleSeconds = 5
)
$p = Start-Process $Exe -PassThru
Start-Sleep -Seconds $SettleSeconds; $p.Refresh(); $cpu0 = $p.TotalProcessorTime.TotalMilliseconds
Start-Sleep -Seconds $IdleSeconds;   $p.Refresh(); $cpu1 = $p.TotalProcessorTime.TotalMilliseconds
"{0}: private {1:N0} MB | working set {2:N0} MB | peak WS {3:N0} MB | idle CPU {4:N1}% of one core | threads {5} | binary {6:N1} MB" -f `
    (Split-Path $Exe -Leaf), ($p.PrivateMemorySize64 / 1MB), ($p.WorkingSet64 / 1MB), ($p.PeakWorkingSet64 / 1MB), `
    (($cpu1 - $cpu0) / ($IdleSeconds * 10)), $p.Threads.Count, ((Get-Item $Exe).Length / 1MB)
Stop-Process -Id $p.Id
