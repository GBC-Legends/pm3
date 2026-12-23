use std::collections::HashMap;
use std::path::PathBuf;

pub(crate) use pm3_common::config::ProcessConfig as PmProcessConfig;

/// Reads the pre-v2 `configs/<name>.proc` `key=value` format. These files are
/// migrated to `<name>.json` by the next `pm3 save`.
pub(crate) fn parse_legacy_proc(s: &str) -> Result<PmProcessConfig, String> {
    let mut map = HashMap::<String, String>::new();
    for line in s.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (k, v) = line
            .split_once('=')
            .ok_or_else(|| format!("invalid line: {line}"))?;
        map.insert(k.trim().to_string(), v.trim().to_string());
    }
    let mut take = |k: &str| map.remove(k).ok_or_else(|| format!("missing {k}"));
    let proc_name = take("proc_name")?;
    let exec_dir = PathBuf::from(take("exec_dir")?);
    let exec_name = PathBuf::from(take("exec_name")?);
    let max_log_size = match map.remove("max_size") {
        Some(v) => Some(
            v.parse::<u64>()
                .map_err(|_| format!("invalid max_size '{v}' (expected whole MiB)"))?,
        ),
        None => None,
    };
    // The legacy format could not represent spaces inside one argument.
    let exec_args = map
        .remove("exec_args")
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let active = map
        .remove("active")
        .map(|v| v == "true" || v == "1")
        .unwrap_or(true);

    let mut cfg = PmProcessConfig::new(proc_name, exec_dir, exec_name, exec_args);
    cfg.active = active;
    cfg.max_log_size = max_log_size;
    cfg.validate()?;
    Ok(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_files_parse_and_bad_sizes_are_errors() {
        let root = if cfg!(windows) { "C:\\" } else { "/" };
        let base = format!("proc_name=api\nexec_dir={root}srv\nexec_name={root}bin\nexec_args=a b\nactive=0\n");
        let cfg = parse_legacy_proc(&base).unwrap();
        assert_eq!(cfg.exec_args, vec!["a", "b"]);
        assert!(!cfg.active);
        assert_eq!(parse_legacy_proc(&format!("{base}max_size=5")).unwrap().max_log_size, Some(5));
        // Previously these silently became 0, which spun the log rotator forever.
        assert!(parse_legacy_proc(&format!("{base}max_size=10M")).is_err());
        assert!(parse_legacy_proc(&format!("{base}max_size=0")).is_err());
    }
}
