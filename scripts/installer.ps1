# Builds Lux-Setup.exe beside the Lux.exe of a release, then installs and removes it once:
# installer.ps1 <folder with Lux.exe, LICENSE, THIRD-PARTY.md and update.toml>. installer/lux.iss says what it is.
param([Parameter(Mandatory)][string] $Folder)
$ErrorActionPreference = 'Stop'
$Folder = (Resolve-Path $Folder).Path

$version = (Select-String -Path "$Folder\update.toml" -Pattern '^version = "([0-9A-Za-z.-]+)"$').Matches[0].Groups[1].Value
# Inno Setup 6 comes with GitHub's Windows.
& "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" /Qp "/DVersion=$version" "/DSource=$Folder" "$PSScriptRoot\..\installer\lux.iss"
if ($LASTEXITCODE -ne 0) { throw "Inno Setup failed with $LASTEXITCODE" }

function Run($program, $more) {
    $p = Start-Process $program -ArgumentList (@('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART') + $more) -Wait -PassThru
    if ($p.ExitCode -ne 0) { throw "$program failed with $($p.ExitCode)" }
}

$installed = "$env:LOCALAPPDATA\Programs\Lux"
$entry = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{DA0928B8-B317-4DB8-BD54-CFDD50003356}_is1'
Run "$Folder\Lux-Setup.exe" @()
if ((Get-FileHash "$installed\Lux.exe").Hash -ne (Get-FileHash "$Folder\Lux.exe").Hash) { throw 'Another Lux.exe was installed' }
if ((Get-ItemProperty $entry).DisplayVersion -ne $version) { throw 'Windows lists another version' }
Run "$installed\unins000.exe" @()
if (Test-Path "$installed\Lux.exe") { throw 'Lux.exe is still there after removing it' }
Write-Output "Lux-Setup.exe $version installs and removes"
