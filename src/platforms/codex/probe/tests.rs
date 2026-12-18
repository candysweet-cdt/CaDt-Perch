use super::*;
fn shell(body: &str) -> Command {
    let path = Path::new(&std::env::var_os("SystemRoot").expect("Windows"))
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let mut cmd = Command::new(path);
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", body])
        .creation_flags(CREATE_NO_WINDOW);
    cmd
}
#[test]
fn actual_anonymous_pipes_complete_offline_quota_and_partial_lines() {
    // Real Windows pipes with an inert synthetic responder; no Codex executable, account or network.
    let c=Pipe::open(shell(r#"
    $null=[Console]::ReadLine()
    [Console]::Write('{"id":0,"result":{"userAgent":"')
    [Console]::WriteLine('fixture","platformFamily":"windows","platformOs":"windows"}}')
    $null=[Console]::ReadLine(); $null=[Console]::ReadLine()
    [Console]::WriteLine('{"id":1,"result":{"account":{"type":"chatgpt"},"requiresOpenaiAuth":true}}')
    $null=[Console]::ReadLine()
    [Console]::WriteLine('{"id":2,"result":{"rateLimitsByLimitId":{"codex":{"primary":{"usedPercent":80,"windowDurationMins":300},"secondary":{"usedPercent":100,"resetsAt":1020}}}}}')
    "#)).unwrap();
    let t = UNIX_EPOCH + Duration::from_secs(1000);
    let usage = view(transport::query(c).unwrap(), t);
    assert!(usage.exhausted);
    assert!(usage.lines[0].contains("20%") && usage.lines[0].contains("300"));
    assert!(usage.lines[1].contains("0%"));
    assert!(!usage.stale(t) && usage.stale(t + Duration::from_secs(20)) && usage.stale(UNIX_EPOCH));
}
#[test]
fn stalled_fixture_returns_by_deadline_and_partial_replies_are_bounded() {
    let mut c = Pipe::open(shell("Start-Sleep -Seconds 30")).unwrap();
    let t = Instant::now();
    assert!(matches!(
        c.read_line(&mut [0; 64], t + Duration::from_millis(90)),
        Err(ReadError::Timeout)
    ));
    drop(c);
    assert!(t.elapsed() < Duration::from_secs(3));
    let mut c = Pipe::open(shell("[Console]::WriteLine('12345678901234')")).unwrap();
    assert!(matches!(
        c.read_line(&mut [0; 4], Instant::now() + Duration::from_secs(6)),
        Err(ReadError::TooMuchOutput)
    ));
}
