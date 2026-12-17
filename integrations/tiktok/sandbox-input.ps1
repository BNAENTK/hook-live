# Only launched with a private stdout pipe from sandbox.mjs.
param([switch]$Fixture,[switch]$Persistent,[switch]$Cached)
$ErrorActionPreference='Stop'
if (![Console]::IsOutputRedirected) { throw "Start with node sandbox.mjs" }
$key='demo'
$secret='demo'
$saveDeveloper=$false
if (!$Fixture -and !$Cached) {
    Add-Type -AssemblyName System.Windows.Forms
    Add-Type -AssemblyName System.Drawing
    [Windows.Forms.Application]::EnableVisualStyles()
    $form=[Windows.Forms.Form]::new()
    $form.Text='HooK Live · TikTok Sandbox'
    $form.StartPosition='Manual'
    $form.Location=[Drawing.Point]::new(50,80)
    $form.ClientSize=[Drawing.Size]::new(510,376)
    $form.Font=[Drawing.Font]::new('Malgun Gothic',10)
    $form.FormBorderStyle='FixedDialog'
    $form.MaximizeBox=$false
    $form.TopMost=$true
    function Add-FormLabel($text,$y,$height=24,$width=472) {
        $label=[Windows.Forms.Label]::new()
        $label.SetBounds(18,$y,$width,$height)
        $label.Text=$text
        $form.Controls.Add($label)
    }
    function New-InputBox($y) {
        $box=[Windows.Forms.TextBox]::new()
        $box.SetBounds(20,$y,464,30)
        $box.UseSystemPasswordChar=$true
        $box.MaxLength=256
        $form.Controls.Add($box)
        return $box
    }
    Add-FormLabel 'HooK Desktop Login 샌드박스 전용' 16
    $prefill=$env:HOOK_SANDBOX_PUBLIC_KEY -cmatch '^[a-zA-Z0-9_-]{6,128}$'
    if ($prefill) {
        Add-FormLabel '오른쪽 Client secret 옆 눈 아이콘을 눌러 표시된 값 전체를 복사한 뒤 ② 칸에 붙여 넣으세요.' 44 52
        Add-FormLabel '① 앱 키 자동 입력 완료' 100
    } else {
        Add-FormLabel 'Chrome의 Credentials에서 눈 아이콘을 눌러 값을 하나씩 복사하세요. TikTok 계정 비밀번호는 입력하지 마세요.' 44 52
        Add-FormLabel '① 왼쪽 앱 키 (Client key)' 100
    }
    $keyBox=New-InputBox 128
    if ($prefill) {
        $keyBox.Text=$env:HOOK_SANDBOX_PUBLIC_KEY
        $keyBox.ReadOnly=$true
        $keyBox.TabStop=$false
    }
    Add-FormLabel '② 오른쪽 비밀 키 (Client secret)' 167
    $secretBox=New-InputBox 195
    $hint=[Windows.Forms.Label]::new()
    $hint.SetBounds(18,235,472,54)
    $hint.AccessibleName='입력 안내'
    $form.Controls.Add($hint)
    if (!$Persistent) { Add-FormLabel '두 값은 PC에 저장하지 않습니다.' 318 26 272 }
    $run=[Windows.Forms.Button]::new()
    $run.Text='로그인 시험 시작'
    $run.SetBounds(301,306,182,46)
    $run.Enabled=$false
    $run.DialogResult='OK'
    $form.Controls.Add($run)
    $change={
        $left=$keyBox.Text.Trim()
        $right=$secretBox.Text.Trim()
        $problem=if (!$left) { '① 첫 칸에 왼쪽 Client key를 붙여 넣으세요.' }
            elseif ($left -match '^[*•●·∙]+$') { '① 가려진 값입니다. 왼쪽 눈 아이콘을 누른 뒤 다시 복사하세요.' }
            elseif ($left.Length -lt 6) { '① 앱 키가 너무 짧습니다. 왼쪽 값 전체를 복사하세요.' }
            elseif (!$right) { '② 두 번째 칸에 오른쪽 Client secret을 붙여 넣으세요.' }
            elseif ($right -match '^[*•●·∙]+$') { '② 가려진 값입니다. 오른쪽 눈 아이콘을 누른 뒤 다시 복사하세요.' }
            elseif ($left -ceq $right) { '두 칸의 값이 같습니다. ② 칸을 비우고 오른쪽 Client secret을 새로 복사하세요.' }
            elseif ($right.Length -lt 12) { '② 비밀 키가 너무 짧습니다. 오른쪽 값 전체를 복사하세요.' }
        $run.Enabled=([string]::IsNullOrEmpty($problem))
        $hint.ForeColor=if ($run.Enabled) { [Drawing.Color]::DarkGreen } else { [Drawing.Color]::DarkRed }
        $hint.Text=if ($run.Enabled) { '입력 완료. 아래 버튼을 누르세요.' } else { $problem }
    }
    $keyBox.Add_TextChanged($change)
    $secretBox.Add_TextChanged($change)
    & $change
    $form.AcceptButton=$run
    if ($Persistent) {
        $form.Text='HooK Live · TikTok 로그인 유지'
        $form.ClientSize=[Drawing.Size]::new(510,444)
        Add-FormLabel '로그인 토큰은 이 Windows 계정에 암호화해 저장합니다.' 295 26
        $save=[Windows.Forms.CheckBox]::new()
        $save.SetBounds(18,326,472,38)
        $save.Text='이 PC에 개발용 비밀 키도 암호화해 저장 (선택)'
        $form.Controls.Add($save)
        $run.SetBounds(260,380,224,44)
        $run.Text='HooK Live 열기'
    }
    if ($prefill) { $form.ActiveControl=$secretBox }
    if($form.ShowDialog() -ne 'OK'){exit 2}
    if ($Persistent) { $saveDeveloper=$save.Checked }
    $key=$keyBox.Text.Trim()
    $secret=$secretBox.Text.Trim()
    $keyBox.Clear()
    $secretBox.Clear()
    $form.Dispose()
}
# Windows PowerShell 5.1 lacks Export*Pem. Use the same ephemeral CNG key on both hosts.
function ConvertTo-Pem([string]$Label, [byte[]]$Bytes) {
    $body=[Convert]::ToBase64String($Bytes,[Base64FormattingOptions]::InsertLineBreaks)
    return "-----BEGIN $Label-----`n$body`n-----END $Label-----"
}
$rsa=[Security.Cryptography.RSACng]::new(2048)
try{
 $csr=[Security.Cryptography.X509Certificates.CertificateRequest]::new('CN=HooK Live Sandbox',$rsa,[Security.Cryptography.HashAlgorithmName]::SHA256,[Security.Cryptography.RSASignaturePadding]::Pkcs1)
 $san=[Security.Cryptography.X509Certificates.SubjectAlternativeNameBuilder]::new()
 $san.AddIpAddress([Net.IPAddress]::Loopback)
 $csr.CertificateExtensions.Add($san.Build())
 $now=[DateTimeOffset]::UtcNow
 $end=if ($Persistent) { $now.AddDays(30) } else { $now.AddMinutes(25) }
 $cert=$csr.CreateSelfSigned($now.AddMinutes(-1),$end)
 try{
    $data=@{clientKey=$key;clientSecret=$secret;saveDeveloper=$saveDeveloper;cert=(ConvertTo-Pem 'CERTIFICATE' $cert.RawData);privateKey=(ConvertTo-Pem 'PRIVATE KEY' ($rsa.Key.Export([Security.Cryptography.CngKeyBlobFormat]::Pkcs8PrivateBlob)))}
    [Console]::Out.WriteLine(($data|ConvertTo-Json -Compress))
 }finally{$cert.Dispose()}
}finally{$rsa.Dispose()}
