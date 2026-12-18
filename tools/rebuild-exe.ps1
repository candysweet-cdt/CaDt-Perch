param(
    # 跳过测试门直接构建（测试门失败后选「2 强行构建」走同一条路）
    [switch]$SkipTest,
    # 不停运行中的栖木：先把运行中的 exe 改名让路，再构建并替换（旧文件下次运行本工具时清理）
    [switch]$KeepRunning,
    # 结束时不等待按键（供自动化调用；双击场景不需要传）
    [switch]$NoWaitKey
)

# rebuild-exe.ps1：一键构建 cadt-perch.exe，先过测试门，再把根目录便携副本替换为新产物。
# 流程：格式检查 → Clippy → 单元/合同测试（-SkipTest 可跳过）；失败时显示摘要，可选
# 「1 复制失败信息到剪贴板（粘贴给 AI 修复）」「2 跳过测试强行构建」「其他退出」。
# 运行中的 exe 会锁住文件：默认先关闭，再用改名让路更新根目录副本；
# 带 -KeepRunning 时全程改名让路（Windows 允许改名运行中的 exe）。
# 注意：本文件 UTF-8（带 BOM）+ CRLF，launcher rebuild-exe.cmd 必须是 ASCII + CRLF。

$ErrorActionPreference = "Stop"
# 子进程输出按 UTF-8 解码：cargo/rustc 输出是 UTF-8，GBK 控制台会把中文测试名解成乱码。
try { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8 } catch { }
$root = Split-Path -Parent $PSScriptRoot
$binExe = Join-Path $root "target\release\cadt-perch.exe"
$target = Join-Path $root "cadt-perch.exe"
$testLog = Join-Path $env:TEMP "cadt-perch-rebuild-tests.log"

# 结束前的「按任意键退出」：无控制台 stdin（管道/CI）时 ReadKey 抛错，回退 ReadLine（EOF 立即返回，不卡）。
function Wait-AnyKey {
    if ($NoWaitKey) { return }
    Write-Host ""
    Write-Host "按任意键退出…" -ForegroundColor DarkGray
    try {
        [void][System.Console]::ReadKey($true)
    } catch {
        $null = [System.Console]::In.ReadLine()
    }
}

# 原生命令输出经 2>&1 进管道时，5.1 会把 stderr 的每一行包成 ErrorRecord；逐条还原成纯文本再 tee，
# 退出码仍由 $LASTEXITCODE 提供。不经 2>&1 的原生调用 stderr 直通控制台，不要给它们加管道。
function Invoke-Logged([string]$LogPath, [scriptblock]$Command) {
    & $Command 2>&1 | ForEach-Object { [string]$_ } | Tee-Object -FilePath $LogPath -Append
}

function Notify-ShellFile([string]$Path, [int]$EventId) {
    try {
        Add-Type -Namespace CaDtShell32 -Name Native -MemberDefinition @'
[DllImport("shell32.dll", CharSet = CharSet.Unicode)]
public static extern void SHChangeNotify(int wEventId, uint uFlags, string dwItem1, string dwItem2);
'@
        # SHCNF_PATH：只刷新指定文件，不重启资源管理器。
        [CaDtShell32.Native]::SHChangeNotify($EventId, 0x00000005, $Path, $null)
    } catch {
        Write-Host "Shell 图标缓存通知失败（不影响 exe）：$($_.Exception.Message)" -ForegroundColor DarkYellow
    }
}

function Clear-ShellIcon([string]$Path) {
    Notify-ShellFile $Path 0x00000000 # SHCNE_DELETE
}

function Update-ShellIcon([string]$Path) {
    Notify-ShellFile $Path 0x00002000 # SHCNE_UPDATEITEM
    Notify-ShellFile $Path 0x00000002 # SHCNE_CREATE
}

function Resolve-Cargo {
    $cmd = Get-Command cargo -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $fallback = Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe"
    if (Test-Path -LiteralPath $fallback) {
        # cargo 的外部子命令（如 cargo-clippy）与 rustc 也在同目录，需要把该目录放进 PATH。
        $env:PATH = (Split-Path -Parent $fallback) + ";" + $env:PATH
        return $fallback
    }
    throw "找不到 cargo：请安装 Rust 工具链，或把 %USERPROFILE%\.cargo\bin 加入 PATH"
}

function Get-KnownProcesses {
    $known = @($binExe, $target)
    return @(Get-Process -ErrorAction SilentlyContinue |
        Where-Object { $_.ProcessName -eq "cadt-perch" -and $known -contains $_.Path })
}

# ---------- 运行中的实例处理（构建替换前） ----------
function Stop-RunningInstances {
    $running = Get-KnownProcesses
    if (-not $running) { return }
    Write-Host "发现运行中的栖木，尝试正常关闭…" -ForegroundColor Cyan
    foreach ($proc in $running) { $null = $proc.CloseMainWindow() }
    $deadline = (Get-Date).AddSeconds(4)
    while ((Get-Date) -lt $deadline) {
        $alive = Get-KnownProcesses | Where-Object { -not $_.HasExited }
        if (-not $alive) { break }
        Start-Sleep -Milliseconds 250
    }
    $alive = Get-KnownProcesses | Where-Object { -not $_.HasExited }
    foreach ($proc in $alive) {
        Write-Host "强制结束：$($proc.Path)" -ForegroundColor Yellow
        Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
    }
    Start-Sleep -Milliseconds 500
    Write-Host "已关闭运行中的实例。" -ForegroundColor DarkGray
}

function Clear-OldRunningFiles([string]$Dir) {
    Get-ChildItem -Path $Dir -Filter "*.running-old*.exe" -File -ErrorAction SilentlyContinue |
        ForEach-Object {
            try { Remove-Item $_.FullName -Force -ErrorAction Stop } catch { }
        }
}

# -KeepRunning：把仍被占用的旧 exe 改名让路，让新文件以原文件名落地。
function Move-AsideRunningExe([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return $null }
    $aside = Join-Path (Split-Path -Parent $Path) ("cadt-perch.running-old-" + (Get-Date -Format "yyyyMMdd-HHmmss") + ".exe")
    Move-Item -LiteralPath $Path -Destination $aside -Force
    Clear-ShellIcon $Path
    Write-Host "已把运行中的 exe 改名为 $(Split-Path -Leaf $aside)" -ForegroundColor DarkGray
    return $aside
}

function Test-PeHeader([string]$Path) {
    $head = New-Object byte[] 2
    $stream = [System.IO.File]::OpenRead($Path)
    try { [void]$stream.Read($head, 0, 2) } finally { $stream.Dispose() }
    return ($head[0] -eq 0x4D -and $head[1] -eq 0x5A)
}

# ---------- 构建并发布 ----------
function Build-AndReplace {
    Clear-OldRunningFiles $root
    Clear-OldRunningFiles (Split-Path -Parent $binExe)

    $asideBin = $null
    $asideRoot = $null
    if ($KeepRunning) {
        $asideBin = Move-AsideRunningExe $binExe
        $asideRoot = Move-AsideRunningExe $target
    } else {
        Stop-RunningInstances
        Clear-OldRunningFiles $root
    }

    $buildFailed = $false
    try {
        Push-Location $root
        try {
            $cargo = Resolve-Cargo
            Write-Host "cargo build --release --locked → $binExe" -ForegroundColor Cyan
            & $cargo build --release --locked
            if ($LASTEXITCODE -ne 0) {
                throw "cargo build 失败（退出码 $LASTEXITCODE）：$binExe"
            }
        } finally {
            Pop-Location
        }
        if (-not (Test-Path -LiteralPath $binExe)) { throw "构建产物不存在：$binExe" }
        if (-not (Test-PeHeader $binExe)) { throw "构建产物不是有效的 PE 文件：$binExe" }

        Update-PortableExe
    } catch {
        $buildFailed = $true
        # 构建失败时把 -KeepRunning 改名让路的旧文件放回原位，避免根目录副本消失。
        if ($asideBin -and -not (Test-Path -LiteralPath $binExe) -and (Test-Path -LiteralPath $asideBin)) {
            try { Move-Item -LiteralPath $asideBin -Destination $binExe -Force } catch { }
        }
        if ($asideRoot -and -not (Test-Path -LiteralPath $target) -and (Test-Path -LiteralPath $asideRoot)) {
            try { Move-Item -LiteralPath $asideRoot -Destination $target -Force } catch { }
            Update-ShellIcon $target
        }
        throw
    } finally {
        if (-not $buildFailed -and $asideBin) {
            Remove-Item -LiteralPath $asideBin -Force -ErrorAction SilentlyContinue
        }
    }

    $version = ""
    try {
        $cargoToml = Get-Content -LiteralPath (Join-Path $root "Cargo.toml") -Raw
        if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') { $version = $Matches[1] }
    } catch { }
    if (-not $version) {
        $version = (Get-Item -LiteralPath $target).VersionInfo.ProductVersion
    }
    $sizeKB = [math]::Round((Get-Item -LiteralPath $target).Length / 1KB, 1)
    Write-Host ""
    Write-Host "完成：$target" -ForegroundColor Green
    Write-Host ("版本 " + $version + " · " + $sizeKB + " KB · 构建于 " + (Get-Date -Format "HH:mm:ss"))
}

function Update-PortableExe {
    # Windows 按“路径 + 文件名”缓存 exe 图标；同名覆盖会保留旧图标。先移走旧文件，
    # 让新 cadt-perch.exe 以全新文件身份创建（旧文件作为 .running-old 副本随后清理）。
    $aside = $null
    if (Test-Path -LiteralPath $target) {
        $stamp = Get-Date -Format "yyyyMMdd-HHmmss"
        $aside = Join-Path $root ("cadt-perch.running-old-" + $stamp + ".exe")
        try {
            Move-Item -LiteralPath $target -Destination $aside -Force
            Clear-ShellIcon $target
        } catch {
            throw "无法替换根目录 exe（可能仍在运行）：$($_.Exception.Message)"
        }
    }
    try {
        Copy-Item -LiteralPath $binExe -Destination $target -Force
    } catch {
        if ($aside) { Move-Item -LiteralPath $aside -Destination $target -Force -ErrorAction SilentlyContinue }
        throw
    }
    if ($aside) { Remove-Item -LiteralPath $aside -Force -ErrorAction SilentlyContinue }
    Update-ShellIcon $target
}

# ---------- 主流程 ----------
try {
    if (-not $SkipTest) {
        Remove-Item $testLog -ErrorAction SilentlyContinue
        Write-Host "[1/2] 测试门（输出同时写入 $testLog）" -ForegroundColor Cyan

        $cargo = Resolve-Cargo
        # native 命令的 stderr 经 2>&1 进管道时不允许被 ErrorActionPreference=Stop 打断
        $PSNativeCommandUseErrorActionPreference = $false
        $prevEAP = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        Push-Location $root
        try {
            Write-Host ""
            Write-Host "—— 格式检查（cargo fmt -- --check）——" -ForegroundColor DarkGray
            Invoke-Logged $testLog { & $cargo fmt -- --check }
            $fmtFail = $LASTEXITCODE -ne 0

            Write-Host ""
            Write-Host "—— Clippy（cargo clippy --all-targets --locked -- -D warnings）——" -ForegroundColor DarkGray
            Invoke-Logged $testLog { & $cargo clippy --all-targets --locked -- -D warnings }
            $clippyFail = $LASTEXITCODE -ne 0

            Write-Host ""
            Write-Host "—— 测试（cargo test --locked）——" -ForegroundColor DarkGray
            Invoke-Logged $testLog { & $cargo test --locked }
            $testFail = $LASTEXITCODE -ne 0
        } finally {
            Pop-Location
            $ErrorActionPreference = $prevEAP
        }

        if ($fmtFail -or $clippyFail -or $testFail) {
            Write-Host ""
            $bad = @()
            if ($fmtFail) { $bad += "格式" }
            if ($clippyFail) { $bad += "Clippy" }
            if ($testFail) { $bad += "测试" }
            Write-Host ("[X] 测试未通过（" + ($bad -join " / ") + "）。失败摘要（最后 60 行）：") -ForegroundColor Red
            Get-Content $testLog -Tail 60 | ForEach-Object { Write-Host $_ }
            Write-Host ""
            Write-Host "完整测试输出：$testLog" -ForegroundColor DarkGray
            Write-Host "输入 1 复制完整失败信息到剪贴板 / 输入 2 跳过测试强行构建 / 其他直接退出" -ForegroundColor Yellow
            $choice = [System.Console]::In.ReadLine()
            if ([string]::IsNullOrEmpty($choice)) { $choice = "" }
            $choice = $choice.Trim()
            if ($choice -eq "1") {
                Set-Clipboard -Value (Get-Content $testLog -Raw)
                Write-Host "已复制完整测试输出到剪贴板，可直接粘贴给 AI 修复。" -ForegroundColor Green
                return
            }
            if ($choice -eq "2") {
                Write-Host "跳过测试门，强行构建…" -ForegroundColor Yellow
            } else {
                return
            }
        } else {
            Write-Host ""
            Write-Host "[✓] 测试门通过，开始构建…" -ForegroundColor Green
        }
    }

    Write-Host "[2/2] 构建并替换根目录副本" -ForegroundColor Cyan
    $binDir = Split-Path -Parent $binExe
    New-Item -ItemType Directory -Force -Path $binDir | Out-Null
    $lockPath = Join-Path $binDir ".rebuild.lock"
    try {
        $buildLock = [System.IO.File]::Open($lockPath, "OpenOrCreate", "ReadWrite", "None")
    } catch [System.IO.IOException] {
        throw "无法取得构建锁（可能有其他构建任务正在运行）：$($_.Exception.Message)"
    }
    try {
        Build-AndReplace
    } finally {
        $buildLock.Dispose()
    }
} catch {
    Write-Host ""
    Write-Host "[X] 出错：$($_.Exception.Message)" -ForegroundColor Red
    if ($_.Exception.Message -notmatch "cargo build 失败") {
        Write-Host $_.ScriptStackTrace -ForegroundColor DarkGray
    }
} finally {
    Wait-AnyKey
}
