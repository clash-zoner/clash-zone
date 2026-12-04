//! `cargo xtask memcmp`: the memory and CPU a desktop app really uses, summed over its process
//! tree (WebView helpers included), with the proxy core left out so apps compare fairly.
//!
//! Reads `/proc`, so it runs on Linux only. PSS is used where readable; processes behind a
//! capability wrapper only expose RSS, which the report marks.

use std::{fs, thread, time::Duration};

/// What to measure.
pub struct Target {
    /// Root processes are those whose command line contains this.
    pub matching: String,
    /// Processes whose command line contains any of these are left out, with their children.
    pub excluding: Vec<String>,
    pub seconds: u64,
}

/// One sample of the whole tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Sample {
    pss_kb: u64,
    rss_kb: u64,
    /// Processes whose PSS could not be read, so RSS stands in.
    rss_only: u64,
    cpu_ticks: u64,
    switches: u64,
}

fn read(path: String) -> Option<String> {
    fs::read_to_string(path).ok()
}

fn field(text: &str, key: &str) -> Option<u64> {
    text.lines()
        .find(|line| line.starts_with(key))
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|value| value.parse().ok())
}

fn pids() -> Vec<u32> {
    fs::read_dir("/proc")
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
                .collect()
        })
        .unwrap_or_default()
}

fn parent(pid: u32) -> Option<u32> {
    read(format!("/proc/{pid}/status"))
        .and_then(|status| field(&status, "PPid:"))
        .and_then(|ppid| u32::try_from(ppid).ok())
}

fn command_line(pid: u32) -> String {
    fs::read(format!("/proc/{pid}/cmdline"))
        .map(|bytes| String::from_utf8_lossy(&bytes).replace('\0', " "))
        .unwrap_or_default()
}

/// The matching roots and all their descendants, minus excluded subtrees.
fn tree(target: &Target) -> Vec<u32> {
    let all = pids();
    let excluded = |pid: u32| {
        let line = command_line(pid);
        target
            .excluding
            .iter()
            .any(|pattern| line.contains(pattern.as_str()))
    };
    let mut members: Vec<u32> = all
        .iter()
        .copied()
        .filter(|pid| {
            *pid != std::process::id() && command_line(*pid).contains(target.matching.as_str())
        })
        .filter(|pid| !excluded(*pid))
        .collect();
    let mut grew = true;
    while grew {
        let children: Vec<u32> = all
            .iter()
            .copied()
            .filter(|pid| !members.contains(pid))
            .filter(|pid| parent(*pid).is_some_and(|ppid| members.contains(&ppid)))
            .filter(|pid| !excluded(*pid))
            .collect();
        grew = !children.is_empty();
        members.extend(children);
    }
    members
}

fn sample(target: &Target) -> Sample {
    tree(target)
        .into_iter()
        .fold(Sample::default(), |total, pid| {
            let status = read(format!("/proc/{pid}/status")).unwrap_or_default();
            let rss = field(&status, "VmRSS:").unwrap_or(0);
            let pss =
                read(format!("/proc/{pid}/smaps_rollup")).and_then(|rollup| field(&rollup, "Pss:"));
            let cpu = read(format!("/proc/{pid}/stat"))
                .and_then(|stat| {
                    // Fields after the parenthesised command: utime and stime are the 12th and 13th.
                    let fields: Vec<u64> = stat
                        .rsplit_once(')')?
                        .1
                        .split_whitespace()
                        .filter_map(|value| value.parse().ok())
                        .collect();
                    Some(fields.get(10)? + fields.get(11)?)
                })
                .unwrap_or(0);
            let switches = fs::read_dir(format!("/proc/{pid}/task"))
                .map(|tasks| {
                    tasks
                        .filter_map(Result::ok)
                        .filter_map(|task| read(format!("{}/status", task.path().display())))
                        .map(|status| {
                            field(&status, "voluntary_ctxt_switches:").unwrap_or(0)
                                + field(&status, "nonvoluntary_ctxt_switches:").unwrap_or(0)
                        })
                        .sum()
                })
                .unwrap_or(0);
            Sample {
                pss_kb: total.pss_kb + pss.unwrap_or(rss),
                rss_kb: total.rss_kb + rss,
                rss_only: total.rss_only + u64::from(pss.is_none()),
                cpu_ticks: total.cpu_ticks + cpu,
                switches: total.switches + switches,
            }
        })
}

/// Sample once a second and report the median and peak memory, CPU use and wakeups.
pub fn run(label: &str, target: &Target) -> Result<String, String> {
    let first = sample(target);
    if first.rss_kb == 0 {
        return Err(format!("no process matches {:?}", target.matching));
    }
    let mut samples = vec![first];
    for _ in 0..target.seconds {
        thread::sleep(Duration::from_secs(1));
        samples.push(sample(target));
    }
    let last = samples.last().copied().unwrap_or(first);
    let mut pss: Vec<u64> = samples.iter().map(|sample| sample.pss_kb).collect();
    pss.sort_unstable();
    let median = pss[pss.len() / 2];
    let peak = pss.last().copied().unwrap_or(median);
    // RSS too, for comparing against apps whose PSS cannot be read: it counts shared pages in
    // full in every process, so a multi-process app's sum is an upper bound.
    let mut rss: Vec<u64> = samples.iter().map(|sample| sample.rss_kb).collect();
    rss.sort_unstable();
    let median_rss = rss[rss.len() / 2];
    // USER_HZ is 100 on every Linux this runs on.
    let cpu_percent =
        (last.cpu_ticks.saturating_sub(first.cpu_ticks)) as f64 / target.seconds.max(1) as f64;
    let wakeups =
        last.switches.saturating_sub(first.switches) as f64 / target.seconds.max(1) as f64;
    let marker = match last.rss_only {
        0 => "",
        _ => " (RSS where PSS was unreadable)",
    };
    Ok(format!(
        "| {label} | {:.1} MB | {:.1} MB | {:.1} MB | {cpu_percent:.1}% | {wakeups:.0}/s |{marker}",
        median as f64 / 1024.0,
        peak as f64 / 1024.0,
        median_rss as f64 / 1024.0,
    ))
}
