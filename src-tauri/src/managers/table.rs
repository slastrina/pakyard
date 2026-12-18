//! Reading the fixed-width tables winget, scoop and snap print.

/// Rows of a table whose header line contains every one of `required` column names.
/// Column boundaries come from where each header word starts (measured in characters, so
/// wide names don't shift the columns).
pub fn parse(text: &str, required: &[&str]) -> Vec<Vec<(String, String)>> {
    let lines: Vec<&str> = text.lines().map(|l| l.rsplit('\r').next().unwrap_or(l)).collect();
    let Some(h) = lines.iter().position(|l| required.iter().all(|r| has_col(l, r))) else {
        return vec![];
    };
    let header: Vec<char> = lines[h].chars().collect();
    // Column starts: a non-space after a space (or the first character).
    let mut cols: Vec<(usize, String)> = vec![];
    let mut i = 0;
    while i < header.len() {
        if header[i] != ' ' && (i == 0 || header[i - 1] == ' ') {
            let start = i;
            while i < header.len() && header[i] != ' ' {
                i += 1;
            }
            let name: String = header[start..i].iter().collect();
            cols.push((start, name.trim().to_string()));
        }
        i += 1;
    }
    // PowerShell tables (scoop) separate headings by one space but underline each column
    // with its own run of dashes: those runs are the real boundaries.
    if let Some(dashes) = lines.get(h + 1) {
        let d: Vec<char> = dashes.chars().collect();
        let groups = d.windows(2).filter(|w| w[0] == ' ' && w[1] == '-').count() + usize::from(d.first() == Some(&'-'));
        if groups > 1 && d.iter().all(|c| *c == '-' || *c == ' ') {
            let starts: Vec<usize> = (0..d.len()).filter(|&i| d[i] == '-' && (i == 0 || d[i - 1] == ' ')).collect();
            cols = starts
                .iter()
                .enumerate()
                .map(|(k, &s)| {
                    let e = starts.get(k + 1).copied().unwrap_or(header.len()).min(header.len());
                    let name: String = header[s.min(header.len())..e].iter().collect();
                    (s, name.trim().to_string())
                })
                .collect();
        }
    }
    let mut rows = vec![];
    for line in &lines[h + 1..] {
        let t = line.trim();
        if t.is_empty() || t.chars().all(|c| c == '-' || c == ' ' || c == '—') {
            continue;
        }
        // Footers like "3 upgrades available." end the table.
        if !line.starts_with(' ') && t.ends_with('.') && t.split_whitespace().count() > 2 && cols.len() > 2 && !t.contains("  ") {
            break;
        }
        let chars: Vec<char> = line.chars().collect();
        let mut row = vec![];
        for (k, (start, name)) in cols.iter().enumerate() {
            let end = cols.get(k + 1).map(|c| c.0).unwrap_or(chars.len());
            let cell: String = if *start < chars.len() {
                chars[*start..end.min(chars.len())].iter().collect()
            } else {
                String::new()
            };
            row.push((name.clone(), cell.trim().to_string()));
        }
        rows.push(row);
    }
    rows
}

fn has_col(line: &str, name: &str) -> bool {
    line.split_whitespace().any(|w| w == name) || line.contains(&format!("{name} "))
}

pub fn cell<'a>(row: &'a [(String, String)], name: &str) -> Option<&'a str> {
    row.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str()).filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winget_upgrade() {
        let out = "   - \\ |\r\nName               Id                     Version   Available Source\n---------------------------------------------------------------------\nMozilla Firefox    Mozilla.Firefox        120.0     121.0     winget\nGit                Git.Git                2.42.0    2.43.0    winget\n2 upgrades available.\n";
        let rows = parse(out, &["Name", "Id", "Version", "Available"]);
        assert_eq!(rows.len(), 2);
        assert_eq!(cell(&rows[0], "Id"), Some("Mozilla.Firefox"));
        assert_eq!(cell(&rows[1], "Available"), Some("2.43.0"));
        assert_eq!(cell(&rows[0], "Name"), Some("Mozilla Firefox"));
    }

    #[test]
    fn scoop_status() {
        let out = "Name Installed Version Latest Version Missing Dependencies Info\n---- ----------------- -------------- -------------------- ----\ngit  2.42.0            2.43.0\n7zip 23.01             24.01\n";
        let rows = parse(out, &["Name", "Installed"]);
        assert_eq!(rows.len(), 2);
        assert_eq!(cell(&rows[0], "Latest Version"), Some("2.43.0"));
        assert_eq!(cell(&rows[1], "Installed Version"), Some("23.01"));
    }

    #[test]
    fn snap_list() {
        let out = "Name    Version   Rev    Tracking       Publisher   Notes\ncore22  20240111  1122   latest/stable  canonical✓  base\nfirefox 121.0-1   3600   latest/stable  mozilla✓    -\n";
        let rows = parse(out, &["Name", "Version", "Rev"]);
        assert_eq!(rows.len(), 2);
        assert_eq!(cell(&rows[1], "Version"), Some("121.0-1"));
    }
}
