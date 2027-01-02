//! Linux process identity across launcher restarts and PID reuse.
use std::{fs, io};

fn start_ticks(stat: &str) -> io::Result<Option<i64>> {
    // comm can contain whitespace and ')' characters. Field 3 follows the last ')'.
    let mut fields = stat
        .rsplit_once(')')
        .ok_or(io::ErrorKind::InvalidData)?
        .1
        .split_whitespace();
    if matches!(fields.next(), Some("Z" | "X")) {
        return Ok(None);
    }
    let ticks = fields.nth(18).ok_or(io::ErrorKind::InvalidData)?;
    ticks
        .parse()
        .map(Some)
        .map_err(|_| io::ErrorKind::InvalidData.into())
}

pub fn identity(pid: u32) -> io::Result<Option<i64>> {
    let stat = match fs::read_to_string(format!("/proc/{pid}/stat")) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    let Some(ticks) = start_ticks(&stat)? else {
        return Ok(None);
    };
    // Linux x86_64 reports field 22 in USER_HZ (100 ticks per second).
    let boot: i64 = fs::read_to_string("/proc/stat")?
        .lines()
        .find_map(|line| line.strip_prefix("btime "))
        .and_then(|v| v.parse().ok())
        .ok_or(io::ErrorKind::InvalidData)?;
    Ok(Some(boot * 1_000_000 + ticks * 10_000))
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_linux_process_names_and_zombies() {
        let stat = format!("42 (java ) worker) S {}123456 0", "1 ".repeat(18));
        assert_eq!(super::start_ticks(&stat).unwrap(), Some(123456));
        assert_eq!(super::start_ticks("42 (java) Z").unwrap(), None);
        assert!(super::start_ticks("invalid").is_err());
    }
}
