#requires -Version 5.1
# Run in a fresh STA process after scripts/installer/preview/build.py.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName PresentationCore,PresentationFramework,WindowsBase
$path = (Resolve-Path "$PSScriptRoot\..\..\target\setup-design\Tongjia-WPF-Preview.exe").Path
$assembly = [Reflection.Assembly]::LoadFrom($path)
$kind = $assembly.GetType('Wizard', $true)
$wizard = [Activator]::CreateInstance($kind, $true)
$window = $kind.GetField('window', [Reflection.BindingFlags]'Instance,NonPublic').GetValue($wizard)
$window.ShowActivated = $false
$window.ShowInTaskbar = $false
$window.WindowStartupLocation = 'Manual'
$window.Left = $window.Top = -12000

function Invoke-TongjiaButton([string]$id) {
    $control = $window.FindName($id)
    if (!$control.IsVisible -or !$control.IsEnabled) { throw "Unavailable control $id" }
    $control.RaiseEvent([System.Windows.RoutedEventArgs]::new([System.Windows.Controls.Primitives.ButtonBase]::ClickEvent))
    $window.UpdateLayout()
}
function Get-TongjiaText {
    $doc = $article.Document
    [System.Windows.Documents.TextRange]::new($doc.ContentStart, $doc.ContentEnd).Text
}

try {
    $window.Show()
    $article = $window.FindName('Article')
    if (!$window.FindName('Desktop').IsChecked) { throw 'Shortcut should be selected' }
    $voice=$window.FindName('Voice')
    $ctx=$window.FindName('Context')
    $edition=$window.FindName('Edition')
    if ($voice.IsChecked -or !$ctx.IsChecked -or $edition.Text -ne '上下文版') { throw 'Unexpected model defaults' }
    $voice.IsChecked=$true
    if ($edition.Text -ne '完整版') { throw 'Voice opt-in failed' }
    $ctx.IsChecked=$false
    if ($edition.Text -ne '语音版') { throw 'Voice-only failed' }
    $voice.IsChecked=$false
    if ($edition.Text -ne '键盘版') { throw 'Keyboard-only failed' }
    $ctx.IsChecked=$true
    Invoke-TongjiaButton Terms
    if ((Get-TongjiaText) -match '(?m)^(#|---)|\*\*|\]\(|\x60|\\\r?$' -or
        (Get-TongjiaText) -notmatch 'wotrix@foxmail.com') { throw 'Broken terms rendering' }
    foreach ($target in 'LICENSE', 'NOTICE.md') {
        $link = $article.Document.Blocks | ForEach-Object { $_.Inlines } |
            Where-Object { $_.ToolTip -eq $target } | Select-Object -First 1
        $link.RaiseEvent([System.Windows.RoutedEventArgs]::new([System.Windows.Documents.Hyperlink]::ClickEvent))
        $expected = if ($target -eq 'LICENSE') { 'GENERAL PUBLIC LICENSE' } else { 'LightGBM' }
        if ((Get-TongjiaText) -notmatch $expected) { throw "Missing embedded $target" }
        Invoke-TongjiaButton BackReader
    }
    Invoke-TongjiaButton ReadPrivacy
    if ((Get-TongjiaText) -notmatch '八、联系我们') { throw 'Incomplete privacy policy' }
    $article.ScrollToVerticalOffset(450)
    $article.UpdateLayout()
    Invoke-TongjiaButton Larger
    if ($article.Document.FontSize -ne 18) { throw 'Font size did not increase' }
    Invoke-TongjiaButton Smaller
    Invoke-TongjiaButton ReadTerms
    Invoke-TongjiaButton ReadPrivacy
    if ([Math]::Abs($article.VerticalOffset - 450) -gt 3) { throw 'Lost reading position' }
    Invoke-TongjiaButton BackReader
    if ($window.FindName('Consent').IsChecked) { throw 'Reading must not imply consent' }
    Invoke-TongjiaButton Close
    if (!$window.FindName('Stay').IsDefault) { throw 'Enter should keep setup open' }
    Invoke-TongjiaButton Stay
    if (!$window.FindName('Install').IsDefault) { throw 'Install action not restored' }
    Write-Output 'Installer reader and exit dialog passed'
} finally {
    $window.Hide()
}
