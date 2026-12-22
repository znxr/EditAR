$ErrorActionPreference = "Stop"
Set-Location "$PSScriptRoot\..\.."
Add-Type -AssemblyName System.Windows.Forms, System.Drawing

$app = "$env:LOCALAPPDATA\Programs\EditAR\editar.exe"
$signer = "target\release\editar-release.exe"
$served = "$PWD\target\try"
$shots = "$PWD\dist\shots"
$project = "$env:USERPROFILE\shop"
$settings = "$env:APPDATA\EditAR\settings.json"
$state = "$env:LOCALAPPDATA\EditAR\state\state.json"
$port = 8977
New-Item -ItemType Directory -Force -Path $served, $shots, "$project\src", (Split-Path $settings) | Out-Null

function Shot($name) {
  $bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
  $bitmap = New-Object System.Drawing.Bitmap $bounds.Width, $bounds.Height
  [System.Drawing.Graphics]::FromImage($bitmap).CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
  $bitmap.Save("$shots\$name.png")
}
function Installed { (Get-ItemProperty "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*" | Where-Object DisplayName -eq "EditAR").DisplayVersion }
function Running { [bool](Get-Process editar -ErrorAction SilentlyContinue) }
function Stop-App {
  Get-Process editar -ErrorAction SilentlyContinue | Stop-Process -Force
  Start-Sleep 2
}
function Start-App {
  Start-Process $app -ArgumentList $args
  Start-Sleep 14
  if (-not (Running)) { throw "EditAR is not running" }
}
Add-Type -Namespace Win -Name Policy -MemberDefinition '[DllImport("kernel32.dll")] public static extern bool GetProcessMitigationPolicy(IntPtr process, int policy, out uint flags, IntPtr size);'
function Check-Free {
  if (-not (Running)) { throw "EditAR is not running" }
  foreach ($process in Get-Process editar) {
    $flags = [uint32]0
    if (-not [Win.Policy]::GetProcessMitigationPolicy($process.Handle, 16, [ref]$flags, [IntPtr]4)) { throw "the policy could not be read" }
    if ($flags -band 1) { throw "EditAR inherited the restriction of the installer" }
  }
}
function Press($keys, $wait) {
  [System.Windows.Forms.SendKeys]::SendWait($keys)
  Start-Sleep $wait
}

Set-Content "$project\src\cart.ts" "export const total = (cart: number[]) => cart.reduce((sum, price) => sum + price, 0);"
Set-Content "$project\README.md" "# Shop`n`nA small project to try EditAR."

Start-Process "dist\EditAR-0.1.0-windows-x64-setup.exe" -ArgumentList "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CURRENTUSER" -Wait
if ((Installed) -ne "0.1.0") { throw "the installer left version '$(Installed)'" }

& $signer keygen | Set-Content "$served\key"
$env:EDITAR_UPDATE_KEY = ((Get-Content "$served\key")[1] -split "\s+")[1]
$env:EDITAR_UPDATE_URL = "http://127.0.0.1:$port/editar.json"
Copy-Item "dist\EditAR-9.9.9-windows-x64-setup.exe" "$served\setup.exe"
& $signer sign --version 9.9.9 --key "$served\key" --base-url "http://127.0.0.1:$port" --pub-date test --artifact "editar-windows-x64=$served\setup.exe" --out "$served\editar.json"
if ($LASTEXITCODE -ne 0) { throw "the signature failed" }
$server = Start-Process python -ArgumentList "-m", "http.server", "$port", "--bind", "127.0.0.1", "--directory", "`"$served`"" -PassThru -WindowStyle Hidden

try {
  Remove-Item -Recurse -Force "$env:APPDATA\EditAR", "$env:LOCALAPPDATA\EditAR" -ErrorAction SilentlyContinue
  Start-App
  Shot "1-welcome"
  Stop-App

  New-Item -ItemType Directory -Force -Path (Split-Path $settings) | Out-Null
  Set-Content $settings '{ "glass": false }'
  Start-App "`"$project\src\cart.ts`""
  Shot "2-available"
  Press "{F1}" 2
  Press "update editar and restart" 2
  Shot "3-command"
  Press "{ENTER}" 5
  Shot "4-working"
  Start-Sleep 45
  Shot "5-updated"
  if ((Installed) -ne "9.9.9") { throw "the update left version '$(Installed)'" }
  if (-not (Running)) { throw "the new version is not running" }
  if (-not (Select-String -Quiet '"version": "9.9.9"' $state)) { throw "the new version did not start" }
  Check-Free
  Stop-App

  Start-Process "$served\setup.exe" -ArgumentList "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CURRENTUSER", "/REDIRECTIONGUARD", "/RELAUNCH=1" -Wait
  Start-Sleep 20
  Shot "6-restricted-setup"
  Check-Free
  Stop-App
} finally {
  Stop-Process $server
}
Write-Output "installed, opened and updated"
