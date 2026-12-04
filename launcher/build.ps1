param([Parameter(Mandatory)][string]$Output,[switch]$ReviewedHotkeys,[switch]$ReviewedMinigames,[switch]$ReviewedRadio,[switch]$ReviewedVehicles,[switch]$ReviewedShop,[string]$ReviewedProfile,[switch]$SmokeTest)
$ErrorActionPreference = 'Stop'
if ((@($ReviewedHotkeys,$ReviewedMinigames,$ReviewedRadio,$ReviewedVehicles,$ReviewedShop,$ReviewedProfile).Where({[bool]$_}).Count) -gt 1) { throw 'Choose one reviewed launcher variant' }
$fx = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319'
$refs = @('PresentationFramework','PresentationCore','WindowsBase') | ForEach-Object { '/reference:' + (Join-Path $fx "WPF\$_.dll") }
$options = @('/nologo','/platform:x64','/optimize+','/codepage:65001',"/out:$Output") + $refs
$options += @('/reference:System.Xaml.dll','/reference:System.Windows.Forms.dll','/reference:System.Xml.Linq.dll',
    '/reference:System.IO.Compression.dll','/reference:System.IO.Compression.FileSystem.dll',
    "/resource:$PSScriptRoot\Panel.xaml,Panel.xaml")
if ($ReviewedHotkeys) { $options += '/define:REVIEWED_HOTKEYS' }
if ($ReviewedMinigames) { $options += '/define:REVIEWED_MINIGAMES' }
if ($ReviewedRadio) { $options += '/define:REVIEWED_RADIO' }
if ($ReviewedVehicles) { $options += '/define:REVIEWED_VEHICLES' }
if ($ReviewedShop) { $options += '/define:REVIEWED_SHOP' }
if ($ReviewedProfile) {
    $profilePath = (Resolve-Path -LiteralPath $ReviewedProfile).Path
    $options += @('/define:REVIEWED_PROFILE', "/resource:$profilePath,ReviewedProfile.xml")
}
if ($SmokeTest) { $options += @('/target:exe','/main:SmokeTest',"$PSScriptRoot\SmokeTest.cs") }
else { $options += '/target:winexe' }
$options += @("$PSScriptRoot\Launcher.cs", "$PSScriptRoot\LaunchProgress.cs", "$PSScriptRoot\SaveReplacement.cs")
& "$fx\csc.exe" @options
if ($LASTEXITCODE) { throw 'Launcher compilation failed' }
