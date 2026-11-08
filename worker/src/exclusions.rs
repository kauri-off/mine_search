use std::{
    net::Ipv4Addr,
    path::{Path, PathBuf},
};

use anyhow::{Context, anyhow, bail};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Exclusions {
    ranges: Vec<(u32, u32)>,
}

impl Exclusions {
    pub fn parse<'a>(entries: impl IntoIterator<Item = &'a str>) -> anyhow::Result<Self> {
        let mut ranges = entries
            .into_iter()
            .map(parse_entry)
            .collect::<anyhow::Result<Vec<_>>>()?;
        ranges.sort_unstable();
        let mut merged: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
        for (start, end) in ranges {
            match merged.last_mut() {
                Some(last) if start <= last.1.saturating_add(1) => last.1 = last.1.max(end),
                _ => merged.push((start, end)),
            }
        }
        Ok(Self { ranges: merged })
    }

    pub fn contains(&self, ip: Ipv4Addr) -> bool {
        let ip = u32::from(ip);
        let idx = self.ranges.partition_point(|(start, _)| *start <= ip);
        idx > 0 && ip <= self.ranges[idx - 1].1
    }

    pub fn contains_str(&self, ip: &str) -> bool {
        ip.parse().is_ok_and(|ip| self.contains(ip))
    }

    pub fn range_count(&self) -> usize {
        self.ranges.len()
    }
}

#[derive(Debug, Clone, Default)]
pub struct ExclusionSource {
    pub inline: Vec<String>,
    pub file: Option<PathBuf>,
}

impl ExclusionSource {
    pub fn load(&self) -> anyhow::Result<Exclusions> {
        let text = match &self.file {
            Some(path) => read(path)?,
            None => String::new(),
        };
        self.build(&text)
    }

    pub async fn reload(&self) -> anyhow::Result<Exclusions> {
        let source = self.clone();
        tokio::task::spawn_blocking(move || source.load()).await?
    }

    fn build(&self, text: &str) -> anyhow::Result<Exclusions> {
        Exclusions::parse(
            self.inline
                .iter()
                .map(String::as_str)
                .chain(text.lines().filter_map(strip_comment)),
        )
    }
}

fn read(path: &Path) -> anyhow::Result<String> {
    std::fs::read_to_string(path)
        .with_context(|| format!("reading exclusion file {}", path.display()))
}

fn strip_comment(line: &str) -> Option<&str> {
    let line = line.split('#').next().unwrap_or("").trim();
    (!line.is_empty()).then_some(line)
}

fn parse_entry(raw: &str) -> anyhow::Result<(u32, u32)> {
    let entry = raw.trim();
    if let Some((addr, prefix)) = entry.split_once('/') {
        let prefix: u32 = prefix
            .trim()
            .parse()
            .ok()
            .filter(|p| *p <= 32)
            .ok_or_else(|| anyhow!("invalid prefix in exclusion {entry:?}"))?;
        let mask = u32::MAX.checked_shl(32 - prefix).unwrap_or(0);
        let start = u32::from(parse_ip(addr, entry)?) & mask;
        return Ok((start, start | !mask));
    }
    if let Some((first, last)) = entry.split_once('-') {
        let (start, end) = (
            u32::from(parse_ip(first, entry)?),
            u32::from(parse_ip(last, entry)?),
        );
        if start > end {
            bail!("reversed range in exclusion {entry:?}");
        }
        return Ok((start, end));
    }
    let ip = u32::from(parse_ip(entry, entry)?);
    Ok((ip, ip))
}

fn parse_ip(addr: &str, entry: &str) -> anyhow::Result<Ipv4Addr> {
    addr.trim()
        .parse()
        .map_err(|_| anyhow!("invalid address in exclusion {entry:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ex(entries: &[&str]) -> Exclusions {
        Exclusions::parse(entries.iter().copied()).unwrap()
    }

    #[test]
    fn matches_single_cidr_and_range() {
        let e = ex(&["1.2.3.4", "10.0.0.0/8", "20.0.0.5-20.0.0.9"]);
        assert!(e.contains_str("1.2.3.4"));
        assert!(!e.contains_str("1.2.3.5"));
        assert!(e.contains_str("10.255.255.255"));
        assert!(!e.contains_str("11.0.0.0"));
        assert!(e.contains_str("20.0.0.5"));
        assert!(e.contains_str("20.0.0.9"));
        assert!(!e.contains_str("20.0.0.10"));
    }

    #[test]
    fn cidr_is_normalised_to_network_boundary() {
        assert!(ex(&["1.2.3.200/24"]).contains_str("1.2.3.1"));
    }

    #[test]
    fn full_and_host_prefixes() {
        assert!(ex(&["0.0.0.0/0"]).contains_str("255.1.1.1"));
        let host = ex(&["9.9.9.9/32"]);
        assert!(host.contains_str("9.9.9.9"));
        assert!(!host.contains_str("9.9.9.8"));
    }

    #[test]
    fn overlapping_and_adjacent_ranges_merge() {
        assert_eq!(
            ex(&["1.0.0.0/24", "1.0.0.128/25", "1.0.1.0/24"]).range_count(),
            1
        );
    }

    #[test]
    fn range_touching_the_top_does_not_overflow() {
        let e = ex(&["255.255.255.0/24", "255.255.255.255"]);
        assert_eq!(e.range_count(), 1);
        assert!(e.contains_str("255.255.255.255"));
    }

    #[test]
    fn invalid_entries_are_rejected() {
        for bad in ["nope", "1.2.3.4/33", "1.2.3.4/x", "2.0.0.0-1.0.0.0", "::1"] {
            assert!(Exclusions::parse([bad]).is_err(), "{bad} should fail");
        }
    }

    #[test]
    fn non_ipv4_lookup_is_not_excluded() {
        assert!(!ex(&["0.0.0.0/0"]).contains_str("example.com"));
    }

    #[test]
    fn file_format_supports_comments_and_inline_merge() {
        let src = ExclusionSource {
            inline: vec!["5.5.5.5".into()],
            file: None,
        };
        let e = src
            .build("# opt-outs\n\n1.1.1.0/24  # requested\n")
            .unwrap();
        assert!(e.contains_str("1.1.1.9"));
        assert!(e.contains_str("5.5.5.5"));
        assert!(!e.contains_str("1.1.2.1"));
    }

    #[test]
    fn missing_file_is_an_error_not_an_empty_list() {
        let src = ExclusionSource {
            inline: vec![],
            file: Some("/nonexistent/minesearch-exclude.conf".into()),
        };
        assert!(src.load().is_err());
    }
}
