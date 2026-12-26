# Test VMs only. Installs agent.ps1 to start with Windows as SYSTEM.
Copy-Item "$PSScriptRoot\agent.ps1" 'C:\agent.ps1' -Force
$action = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument '-NoProfile -ExecutionPolicy Bypass -File C:\agent.ps1'
$settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -RestartCount 99 -RestartInterval (New-TimeSpan -Minutes 1)
Register-ScheduledTask -TaskName 'RewindVmAgent' -Action $action -Settings $settings -Trigger (New-ScheduledTaskTrigger -AtStartup) -User 'SYSTEM' -RunLevel Highest -Force
Start-ScheduledTask -TaskName 'RewindVmAgent'
