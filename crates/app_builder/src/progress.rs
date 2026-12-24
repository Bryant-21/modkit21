/// `[n/m] ...` gives `(n-1)/m` (capped at 1); `done`, `done.` and `=== ... complete ...` give 1.
pub fn progress_fraction_from_line(line: &str) -> Option<f64> {
    let line = line.trim();
    if let Some((current, total)) = line.strip_prefix('[').and_then(|rest| {
        let (current, rest) = rest.split_once('/')?;
        let (total, _) = rest.split_once(']')?;
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        (digits(current) && digits(total)).then(|| (current.parse::<f64>().ok(), total.parse::<f64>().ok()))
    }) {
        let current = (current.unwrap_or(0.0) - 1.0).max(0.0);
        let total = total.unwrap_or(1.0).max(1.0);
        return Some((current / total).min(1.0));
    }
    let lowered = line.to_lowercase();
    (lowered == "done" || lowered == "done." || (lowered.starts_with("===") && lowered.contains("complete"))).then_some(1.0)
}

#[cfg(test)]
mod tests {
    use crate::test_support::golden;

    #[test]
    fn matches_golden() {
        if crate::test_support::parity_missing() { return; }
        for (line, expected) in golden("mod_info")["progress"].as_object().unwrap() {
            assert_eq!(super::progress_fraction_from_line(line), expected.as_f64(), "{line:?}");
        }
    }
}
