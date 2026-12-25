# Looks into a finished Lux.exe: it must take libraries from Windows' own folder only, and need none that
# Windows does not come with.
param([Parameter(Mandatory)][string]$Program)
$ErrorActionPreference = 'Stop'
$bytes = [IO.File]::ReadAllBytes((Resolve-Path $Program))
function Read-U16($at) { [BitConverter]::ToUInt16($bytes, $at) }
function Read-U32($at) { [BitConverter]::ToUInt32($bytes, $at) }

$pe = Read-U32 0x3c
$sections = Read-U16 ($pe + 6)
$optional = $pe + 24
$table = $optional + (Read-U16 ($pe + 20))
function Get-Offset($address) {
    for ($i = 0; $i -lt $sections; $i++) {
        $s = $table + 40 * $i
        $start = Read-U32 ($s + 12)
        if ($address -ge $start -and $address -lt $start + (Read-U32 ($s + 16))) {
            return $address - $start + (Read-U32 ($s + 20))
        }
    }
    throw "Nothing is at address $address"
}
function Get-Directory($number) { Read-U32 ($optional + 112 + 8 * $number) }

$needed = @()
$import = Get-Offset (Get-Directory 1)
while (($name = Read-U32 ($import + 12)) -ne 0) {
    $from = Get-Offset $name
    $end = [Array]::IndexOf($bytes, [byte]0, $from)
    $needed += [Text.Encoding]::ASCII.GetString($bytes, $from, $end - $from)
    $import += 20
}
$needed -join ', '
$runtime = $needed | Where-Object { $_ -match '^(vcruntime|msvcp|libgcc|libstdc|libwinpthread)' }
if ($runtime) { throw "Needs $runtime, which Windows does not come with" }

# DependentLoadFlags, with LOAD_LIBRARY_SEARCH_SYSTEM32 in it.
$flags = Read-U16 ((Get-Offset (Get-Directory 10)) + 0x4e)
if (($flags -band 0x800) -eq 0) { throw 'Takes libraries from its own folder' }
$features = Read-U16 ($optional + 70)
if (($features -band 0x160) -ne 0x160) { throw 'Lacks ASLR or DEP' }
'The program is as it should be.'
