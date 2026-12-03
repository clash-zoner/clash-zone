//! Numbers as people read them.

/// `1536` → `1.5 KB`: binary multiples, one decimal above bytes.
pub fn bytes(count: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    let (value, unit) = UNITS
        .iter()
        .scan(count as f64, |value, unit| {
            *value /= 1024.0;
            Some((*value, *unit))
        })
        .take_while(|(value, _)| *value >= 1.0)
        .last()
        .unwrap_or((count as f64, "B"));
    match unit {
        "B" => format!("{count} B"),
        unit => format!("{value:.1} {unit}"),
    }
}

/// A transfer rate: [`bytes`] per second.
pub fn rate(per_second: u64) -> String {
    format!("{}/s", bytes(per_second))
}

#[cfg(test)]
mod tests {
    #[test]
    fn sizes_and_rates() {
        assert_eq!(
            [0, 1023, 1536, 5 * 1024 * 1024, 3 * 1024 * 1024 * 1024].map(super::bytes),
            ["0 B", "1023 B", "1.5 KB", "5.0 MB", "3.0 GB"].map(String::from)
        );
        assert_eq!(super::rate(2048), "2.0 KB/s");
    }
}
