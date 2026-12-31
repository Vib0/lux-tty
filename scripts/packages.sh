#!/bin/bash
# Writes the files that Scoop, winget and Chocolatey install Lux with: packages.sh <owner/repository> <folder>
#
# <folder> is a release, with its update.toml. The files go to <folder>/packages. This publishes nothing:
# packaging/README.md says where each one goes.
set -euo pipefail
repository=$1
folder=$2

value() { sed -n "s/^$1 = \"\{0,1\}\([0-9A-Za-z.+-]*\)\"\{0,1\}$/\1/p" "$folder/update.toml"; }
version=$(value version)
sha256=$(value sha256)
[[ $repository =~ ^[0-9A-Za-z-]+/[0-9A-Za-z._-]+$ ]] || { echo "Not a repository: $repository" >&2; exit 1; }
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9a-z.]+)?$ && $sha256 =~ ^[0-9a-f]{64}$ ]] ||
  { echo "$folder/update.toml has no version or no SHA-256" >&2; exit 1; }

owner=${repository%/*}
home=https://github.com/$repository
file=$home/releases/download/v$version/Lux.exe
short="Modern SSH terminal with SFTP, RDP, VNC and X11 built in"
long="Fast and flexible: SSH terminals in tabs and splits, the server's files beside them, Remote Desktop, VNC,
  X11 and an encrypted password safe. No account and no telemetry."
released=$(date -u -r "$folder/update.toml" +%F)
setup_sha256=$(sha256sum "$folder/Lux-Setup.exe" | cut -d ' ' -f 1)
out=$folder/packages
rm -rf "$out"
mkdir -p "$out/scoop" "$out/winget" "$out/chocolatey/tools"

# "lux" is a video downloader in Scoop's main bucket, so the command and the package have a longer name.
cat >"$out/scoop/lux-tty.json" <<END
{
    "version": "$version",
    "description": "$short",
    "homepage": "$home",
    "license": "MIT",
    "architecture": {
        "64bit": {
            "url": "$file",
            "hash": "$sha256"
        }
    },
    "bin": [["Lux.exe", "lux-tty"]],
    "shortcuts": [["Lux.exe", "Lux"]],
    "checkver": {
        "url": "https://api.github.com/repos/$repository/releases",
        "regex": "/releases/tag/v([\\\\w.-]+)"
    },
    "autoupdate": {
        "architecture": {
            "64bit": {
                "url": "$home/releases/download/v\$version/Lux.exe",
                "hash": {
                    "url": "\$baseurl/update.toml",
                    "regex": "sha256 = \"(\$sha256)\""
                }
            }
        }
    }
}
END

schema=https://aka.ms/winget-manifest
manifest() { # <kind> <file>
  echo "# yaml-language-server: \$schema=$schema.$1.1.28.0.schema.json"
  echo "PackageIdentifier: $owner.Lux"
  echo "PackageVersion: $version"
  cat
  echo "ManifestType: $1"
  echo "ManifestVersion: 1.28.0"
}
manifest version >"$out/winget/$owner.Lux.yaml" <<END
DefaultLocale: en-US
END
manifest installer >"$out/winget/$owner.Lux.installer.yaml" <<END
Platform:
- Windows.Desktop
MinimumOSVersion: 10.0.17763.0
InstallerType: inno
Scope: user
UpgradeBehavior: install
ReleaseDate: $released
ProductCode: '{DA0928B8-B317-4DB8-BD54-CFDD50003356}_is1'
# What the installer says while Lux is open.
ExpectedReturnCodes:
- InstallerReturnCode: 7
  ReturnResponse: packageInUse
Installers:
- Architecture: x64
  InstallerUrl: $home/releases/download/v$version/Lux-Setup.exe
  InstallerSha256: ${setup_sha256^^}
END
manifest defaultLocale >"$out/winget/$owner.Lux.locale.en-US.yaml" <<END
PackageLocale: en-US
Publisher: $owner
PublisherUrl: https://github.com/$owner
PublisherSupportUrl: $home/issues
PackageName: Lux
PackageUrl: https://lux.vibo.sh
License: MIT
LicenseUrl: $home/blob/v$version/LICENSE
ShortDescription: $short
Description: |-
  $long
Tags:
- mobaxterm
- rdp
- sftp
- ssh
- terminal
- vnc
ReleaseNotesUrl: $home/releases/tag/v$version
END

# Older NuGet clients take no second dot, and compare what is left as text: alpha.9 becomes alpha009.
nuget=$version
if [[ $version =~ ^([0-9.]+)-([a-z]+)\.([0-9]+)$ ]]; then
  nuget=$(printf '%s-%s%03d' "${BASH_REMATCH[1]}" "${BASH_REMATCH[2]}" "$((10#${BASH_REMATCH[3]}))")
fi
cat >"$out/chocolatey/lux-tty.nuspec" <<END
<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://schemas.microsoft.com/packaging/2015/06/nuspec.xsd">
  <metadata>
    <id>lux-tty</id>
    <version>$nuget</version>
    <title>Lux</title>
    <authors>$owner</authors>
    <owners>$owner</owners>
    <iconUrl>https://cdn.jsdelivr.net/gh/$repository@v$version/docs/art/icon.png</iconUrl>
    <projectUrl>https://lux.vibo.sh</projectUrl>
    <packageSourceUrl>$home/blob/main/scripts/packages.sh</packageSourceUrl>
    <projectSourceUrl>$home</projectSourceUrl>
    <bugTrackerUrl>$home/issues</bugTrackerUrl>
    <docsUrl>$home/blob/v$version/docs/wiki/index.md</docsUrl>
    <licenseUrl>$home/blob/v$version/LICENSE</licenseUrl>
    <requireLicenseAcceptance>false</requireLicenseAcceptance>
    <releaseNotes>$home/releases/tag/v$version</releaseNotes>
    <tags>ssh sftp rdp vnc terminal mobaxterm foss</tags>
    <summary>$short</summary>
    <description>$long</description>
  </metadata>
  <files>
    <file src="tools\\**" target="tools" />
  </files>
</package>
END
cat >"$out/chocolatey/tools/chocolateyInstall.ps1" <<END
\$ErrorActionPreference = 'Stop'
\$tools = Split-Path -Parent \$MyInvocation.MyCommand.Definition
\$program = Join-Path \$tools 'Lux.exe'
\$download = @{
    PackageName    = \$env:ChocolateyPackageName
    FileFullPath   = \$program
    Url64bit       = '$file'
    Checksum64     = '$sha256'
    ChecksumType64 = 'sha256'
}
Get-ChocolateyWebFile @download
# "lux" is another package's command, so this one is lux-tty, as in Scoop.
New-Item "\$program.ignore" -ItemType File -Force | Out-Null
Install-BinFile -Name 'lux-tty' -Path \$program -UseStart
\$menu = [Environment]::GetFolderPath('CommonPrograms')
Install-ChocolateyShortcut -ShortcutFilePath (Join-Path \$menu 'Lux.lnk') -TargetPath \$program
END
cat >"$out/chocolatey/tools/chocolateyUninstall.ps1" <<'END'
Uninstall-BinFile -Name 'lux-tty' -Path (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Definition) 'Lux.exe')
$menu = [Environment]::GetFolderPath('CommonPrograms')
Remove-Item (Join-Path $menu 'Lux.lnk') -ErrorAction SilentlyContinue
END
echo "$out: Lux $version"
