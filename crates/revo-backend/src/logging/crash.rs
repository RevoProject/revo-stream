//! Local crash reports. They stay on this machine: whoever wants help decides
//! whether to share one.

/// Reports kept; older ones are deleted.
const KEPT_REPORTS: usize = 10;

/// Writes a report whenever a thread panics, in addition to the usual message.
pub fn install() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        default(panic);
        let report = describe(
            &panic.to_string(),
            &std::backtrace::Backtrace::force_capture().to_string(),
        );
        let _ = write(&report);
    }));
}

fn describe(panic: &str, backtrace: &str) -> String {
    let mut report = format!(
        "RevoStream engine {} ({} {})\nthread: {}\n\n{}\n\n{}\n\nRecent log:\n",
        env!("REVO_BUILD_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::thread::current().name().unwrap_or("unnamed"),
        super::debug::redact_text(panic),
        backtrace,
    );
    // Entries are already redacted.
    for entry in super::debug::recent_entries(100) {
        let detail = entry.detail.map(|d| d.to_string()).unwrap_or_default();
        report.push_str(&format!(
            "{} {} {detail}\n",
            entry.timestamp_ms, entry.action
        ));
    }
    report
}

fn write(report: &str) -> Result<(), String> {
    let dir = crate::utils::fs::runtime_logs_root_dir()?.join("crashes");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis());
    crate::utils::atomic::write_private(dir.join(format!("crash-{stamp}.txt")), report)
        .map_err(|e| e.to_string())?;
    let mut reports: Vec<_> = std::fs::read_dir(&dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "txt"))
        .collect();
    reports.sort();
    let surplus = reports.len().saturating_sub(KEPT_REPORTS);
    for path in &reports[..surplus] {
        let _ = std::fs::remove_file(path);
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn reports_name_the_problem_without_its_secrets() {
    let report = describe("failed at rtmp://u:p@host/app?key=SECRET", "frame 1");
    assert!(report.contains("rtmp://") && report.contains("frame 1"));
    assert!(!report.contains("SECRET") && !report.contains("u:p"));
}
