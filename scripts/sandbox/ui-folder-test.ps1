<#
.SYNOPSIS
  The MSI's folder dialog, driven through UI Automation INSIDE Windows Sandbox (auto-test.ps1
  step 7; Windows PowerShell 5.1). Never run it on your own PC: it installs SyncWatch.

.DESCRIPTION
  Opens the full installer UI of -Msi and checks the install folder rule (ADR 0015):
    a. the folder page shows the default %LOCALAPPDATA%\Programs\SyncWatch\;
    b. a typed folder without the name: the Ready page shows <folder>\SyncWatch\, and Back
       shows the same path in the field;
    c. Program Files: the refusal message, OK, and the wizard stays on the folder page;
    d. a typed folder already named syncwatch\ (lower case, trailing backslash): no second
       SyncWatch folder;
    e. Change... (Browse), a folder picked there, OK: the field shows <folder>\SyncWatch\ at once;
    f. Install from the dialog (launch box cleared), Finish: the files are in that folder;
       then a silent uninstall.
  Prints "UITEST PASS|FAIL <text>" lines and a final "UITEST pass=<n> fail=<n>".
#>
param(
    [Parameter(Mandatory)][string]$Msi,
    [Parameter(Mandatory)][string]$Out,
    [Parameter(Mandatory)][string]$Base
)
$ErrorActionPreference = 'Continue'
# MSI dialogs expose their controls to UI Automation only as unnamed panes, so this talks to the
# controls directly: every control is a Win32 child window (Static, Button, Edit).
Add-Type -TypeDefinition @'
using System; using System.Text; using System.Collections.Generic; using System.Runtime.InteropServices;
public static class MsiUi {
    delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc f, IntPtr l);
    [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr p, EnumProc f, IntPtr l);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool IsWindowEnabled(IntPtr h);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll", CharSet = CharSet.Unicode, EntryPoint = "SendMessageTimeoutW")]
    static extern IntPtr SendText(IntPtr h, int m, IntPtr w, StringBuilder l, int flags, int ms, out IntPtr r);
    [DllImport("user32.dll", CharSet = CharSet.Unicode, EntryPoint = "SendMessageTimeoutW")]
    static extern IntPtr SendStr(IntPtr h, int m, IntPtr w, string l, int flags, int ms, out IntPtr r);
    [DllImport("user32.dll", EntryPoint = "SendMessageTimeoutW")]
    static extern IntPtr SendInt(IntPtr h, int m, IntPtr w, IntPtr l, int flags, int ms, out IntPtr r);
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h, int m, IntPtr w, IntPtr l);
    public static List<IntPtr> Tops(int pid) {
        var r = new List<IntPtr>();
        EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); if (p == (uint)pid && IsWindowVisible(h)) r.Add(h); return true; }, IntPtr.Zero);
        return r;
    }
    public static List<IntPtr> Kids(IntPtr top) {
        var r = new List<IntPtr>();
        EnumChildWindows(top, (h, l) => { r.Add(h); return true; }, IntPtr.Zero);
        return r;
    }
    public static string Cls(IntPtr h) { var s = new StringBuilder(256); GetClassName(h, s, 256); return s.ToString(); }
    public static string Text(IntPtr h) { var s = new StringBuilder(2048); IntPtr r; SendText(h, 0x000D, (IntPtr)2048, s, 2, 3000, out r); return s.ToString(); }
    public static void SetText(IntPtr h, string t) { IntPtr r; SendStr(h, 0x000C, IntPtr.Zero, t, 2, 3000, out r); }
    public static int Checked(IntPtr h) { IntPtr r; SendInt(h, 0x00F0, IntPtr.Zero, IntPtr.Zero, 2, 3000, out r); return (int)r; }
    // BM_CLICK, posted: a button that opens a modal dialog must not block this script.
    public static void Click(IntPtr h) { PostMessage(h, 0x00F5, IntPtr.Zero, IntPtr.Zero); }
    // A mouse click inside a field: the field takes the focus, as when a user clicks into it.
    public static void ClickIn(IntPtr h) {
        PostMessage(h, 0x0201, (IntPtr)1, (IntPtr)((5 << 16) | 5));
        PostMessage(h, 0x0202, IntPtr.Zero, (IntPtr)((5 << 16) | 5));
    }
}
'@
$script:pass = 0; $script:fail = 0
$evidence = Join-Path $Out 'ui-folder-test.txt'
function Note([string]$t) { Out-File -FilePath $evidence -Append -Encoding utf8 -InputObject $t }
function Check([bool]$ok, [string]$what) {
    if ($ok) { $script:pass++; Write-Output "UITEST PASS $what" } else { $script:fail++; Write-Output "UITEST FAIL $what" }
    Note "$(if ($ok) { 'PASS' } else { 'FAIL' }) $what"
}

$msiexec = "$env:SystemRoot\System32\msiexec.exe"
$p = Start-Process $msiexec -ArgumentList @('/i', "`"$Msi`"", '/l*v', "`"$Out\ui-install.log`"") -PassThru

# The installer's visible windows (the wizard, and the refusal dialog or the folder browser).
function Get-SetupWindows { @([MsiUi]::Tops($p.Id)) }
function Get-Controls($w, [string]$class) {
    if (-not $w) { return @() }
    @([MsiUi]::Kids($w) | Where-Object { [MsiUi]::IsWindowVisible($_) -and [MsiUi]::Cls($_) -match $class })
}
function Get-Texts($w) { @(Get-Controls $w '^Static$' | ForEach-Object { [MsiUi]::Text($_) }) }
function Describe($w) { if (-not $w) { return '(no window)' }; (@([MsiUi]::Kids($w) | Where-Object { [MsiUi]::IsWindowVisible($_) } | ForEach-Object { "[{0}] '{1}'" -f [MsiUi]::Cls($_), [MsiUi]::Text($_) })) -join ' ' }
# Waits for an installer window that has a text matching $pattern; returns it or $null.
function Wait-Window([string]$pattern, [int]$seconds = 90) {
    $end = (Get-Date).AddSeconds($seconds)
    while ((Get-Date) -lt $end) {
        foreach ($w in Get-SetupWindows) {
            try { if ((Get-Texts $w) -match $pattern) { return $w } } catch {}
        }
        Start-Sleep -Milliseconds 400
    }
    Note "timeout waiting for /$pattern/; installer windows: $((Get-SetupWindows | ForEach-Object { Describe $_ }) -join ' || ')"
    $null
}
function Get-Button($w, [string]$name) {
    Get-Controls $w '^Button$' | Where-Object { ([MsiUi]::Text($_) -replace '&', '') -eq $name } | Select-Object -First 1
}
function Click($w, [string]$name) {
    $b = Get-Button $w $name
    if (-not $b) { Note "no button $name in: $(Describe $w)"; return $false }
    [void][MsiUi]::SetForegroundWindow($w)
    [MsiUi]::Click($b)
    Start-Sleep -Milliseconds 800
    $true
}
function Get-Field($w) { Get-Controls $w 'Edit' | Select-Object -First 1 }
function Get-FieldValue($w) { $e = Get-Field $w; if ($e) { [MsiUi]::Text($e) } else { '' } }
# Types a path into the folder field like a user: click into it, enter the text. The installer
# reads the field when it loses the focus (the click on Next or OK that follows).
function Set-Field($w, [string]$value) {
    $e = Get-Field $w
    if (-not $e) { Note "no folder field in: $(Describe $w)"; return }
    [void][MsiUi]::SetForegroundWindow($w)
    [MsiUi]::ClickIn($e)
    Start-Sleep -Milliseconds 400
    [MsiUi]::SetText($e, $value)
    Start-Sleep -Milliseconds 300
}
$default = Join-Path $env:LOCALAPPDATA 'Programs\SyncWatch\'

# a. the folder page and its default
# Windows checks the unsigned package for about 2 minutes before the first page (ADR 0015).
$w = Wait-Window 'Welcome to the SyncWatch Setup Wizard' 420
Check ($null -ne $w) 'the installer opens (Welcome page)'
if ($w) { [void](Click $w 'Next') }
$w = Wait-Window '^Destination Folder$'
Check ($null -ne $w) 'Next shows the folder page (Destination Folder)'
if ($w) {
    Note ("folder page texts: " + ((Get-Texts $w) -join ' / '))
    $v = Get-FieldValue $w
    Check ($v -eq $default) "the default folder is $default ($v)"

    # b. a folder without the name
    $typed = Join-Path $Base 'UiApps'
    Set-Field $w $typed; [void](Click $w 'Next')
    $r = Wait-Window 'will be installed in' 30
    $t = if ($r) { (Get-Texts $r | Where-Object { $_ -match 'will be installed in' }) -join ' ' } else { '' }
    Note "ready page: $t"
    Check ($t.Contains("$typed\SyncWatch\")) "typed $typed : the Ready page shows $typed\SyncWatch\ before Install"
    if ($r) { [void](Click $r 'Back') }
    $w = Wait-Window '^Destination Folder$' 30
    $v = Get-FieldValue $w
    Check ($v -eq "$typed\SyncWatch\") "Back: the folder field shows $typed\SyncWatch\ ($v)"

    # c. Program Files is refused with the message; the wizard stays on the folder page
    Set-Field $w 'C:\Program Files'; [void](Click $w 'Next')
    $m = Wait-Window 'Program Files needs administrator rights' 30
    Check ($null -ne $m) 'C:\Program Files: the refusal message is shown'
    if ($m) { Note ("refusal texts: " + ((Get-Texts $m) -join ' / ')); [void](Click $m 'OK') }
    Start-Sleep -Seconds 1
    $w = Wait-Window '^Destination Folder$' 30
    $v = Get-FieldValue $w
    Check ($null -ne $w -and $v -eq 'C:\Program Files\SyncWatch\' -and -not (Wait-Window 'will be installed in' 2)) "after OK the wizard stays on the folder page, which shows where it would have gone ($v)"

    # d. a folder already named syncwatch\ (lower case, trailing backslash, with the user's own file)
    $mine = Join-Path $Base 'UiMine\syncwatch'
    New-Item -ItemType Directory -Force $mine | Out-Null; Set-Content (Join-Path $mine 'notes.txt') 'mine'
    Set-Field $w "$mine\"; [void](Click $w 'Next')
    $r = Wait-Window 'will be installed in' 30
    $t = if ($r) { (Get-Texts $r | Where-Object { $_ -match 'will be installed in' }) -join ' ' } else { '' }
    Check ($t.Contains("$mine\") -and -not $t.ToLower().Contains('syncwatch\syncwatch')) "typed $mine\ : used as is, no second SyncWatch folder ($t)"
    if ($r) { [void](Click $r 'Back') }
    $w = Wait-Window '^Destination Folder$' 30

    # e. Change... (Browse): pick a folder there, OK; the field shows the final path at once
    $picked = Join-Path $Base 'UiBrowse'
    New-Item -ItemType Directory -Force $picked | Out-Null
    [void](Click $w 'Change...')
    $b = Wait-Window 'Change destination folder' 30
    Check ($null -ne $b) 'Change... opens the folder browser'
    if ($b) {
        Set-Field $b "$picked\"
        [void](Click $b 'OK')
        Start-Sleep -Seconds 1
    }
    $w = Wait-Window '^Destination Folder$' 30
    $v = Get-FieldValue $w
    Check ($v -eq "$picked\SyncWatch\") "picked $picked in Browse: the field shows $picked\SyncWatch\ right away ($v)"

    # f. install from the dialog into that folder
    [void](Click $w 'Next')
    $r = Wait-Window 'will be installed in' 30
    $t = if ($r) { (Get-Texts $r | Where-Object { $_ -match 'will be installed in' }) -join ' ' } else { '' }
    Check ($t.Contains("$picked\SyncWatch\")) "the Ready page shows $picked\SyncWatch\ ($t)"
    if ($r) { [void](Click $r 'Install') }
    $x = Wait-Window 'Completed the SyncWatch Setup Wizard' 600
    Check ($null -ne $x) 'Install finishes with no prompt (Completed page)'
    if ($x) {
        $cb = Get-Controls $x '^Button$' | Where-Object { [MsiUi]::Text($_) -match 'Launch' } | Select-Object -First 1
        if ($cb -and [MsiUi]::Checked($cb) -eq 1) { [MsiUi]::Click($cb); Start-Sleep -Milliseconds 500 }
        Note "launch box: $(if ($cb) { [MsiUi]::Checked($cb) } else { 'not found' })"
        [void](Click $x 'Finish')
    }
    $p.WaitForExit(60000) | Out-Null
    Check ($p.HasExited -and $p.ExitCode -eq 0) "the installer exits with 0 ($(if ($p.HasExited) { $p.ExitCode } else { 'still running' }))"
    Check ((Test-Path "$picked\SyncWatch\syncwatch.exe") -and -not (Test-Path "$picked\syncwatch.exe") -and -not (Test-Path (Join-Path $default 'syncwatch.exe'))) "the files are in $picked\SyncWatch only"
    $reg = (Get-ItemProperty 'HKCU:\Software\SyncWatch\SyncWatch' -ErrorAction SilentlyContinue).InstallDir
    Check ($reg -eq "$picked\SyncWatch\") "the folder is remembered (HKCU InstallDir = $reg)"
    Check (@(Get-ChildItem $mine -Force).Count -eq 1 -and -not (Test-Path (Join-Path $Base 'UiApps'))) 'folders typed but not installed to are untouched (no files, nothing created)'
}
if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }
Get-Process syncwatch -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue

# Remove what the dialog installed (silently).
$wi = New-Object -ComObject WindowsInstaller.Installer
foreach ($c in $wi.RelatedProducts('{B04C9E7E-3415-4C46-8DCF-6B4E8DDD2472}')) {
    $u = Start-Process $msiexec -ArgumentList @('/x', [string]$c, '/qn', 'REMOVEUSERDATA=1', '/l*v', "`"$Out\ui-uninstall.log`"") -Wait -PassThru
    Check ($u.ExitCode -eq 0 -and -not (Test-Path "$picked\SyncWatch")) "silent uninstall removes $picked\SyncWatch (exit $($u.ExitCode))"
}
Write-Output "UITEST pass=$($script:pass) fail=$($script:fail)"
