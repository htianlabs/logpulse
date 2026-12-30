//! Zero-allocation JSONL byte-slice scanner extracting `route`, `status`, and `latency_us`
//! without building a DOM tree or allocating per-line Strings.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedRecord<'a> {
    pub route: &'a [u8],
    pub status: u16,
    pub latency_us: u64,
}

/// Scans a single JSONL object line (`{"route":"/v1/pay","status":200,"latency_us":1420}`)
/// using zero heap allocations. Accepts `route`/`path`, `status`/`code`, and `latency_us`/`latency_ms`.
#[inline]
pub fn parse_jsonl_line(line: &[u8]) -> Option<ParsedRecord<'_>> {
    let trimmed = trim_ascii(line);
    if trimmed.len() < 10 || trimmed[0] != b'{' {
        return None;
    }

    let mut route: Option<&[u8]> = None;
    let mut status: Option<u16> = None;
    let mut latency_us: Option<u64> = None;

    let mut i = 1;
    let n = trimmed.len();

    while i < n {
        // Advance to next string key opening quote
        while i < n && trimmed[i] != b'"' {
            i += 1;
        }
        if i >= n {
            break;
        }
        let key_start = i + 1;
        i = find_unescaped_quote(trimmed, key_start)?;
        let key = &trimmed[key_start..i];
        i += 1;

        // Skip whitespace and ':'
        while i < n && (trimmed[i] == b' ' || trimmed[i] == b'\t') {
            i += 1;
        }
        if i >= n || trimmed[i] != b':' {
            return None;
        }
        i += 1;
        while i < n && (trimmed[i] == b' ' || trimmed[i] == b'\t') {
            i += 1;
        }
        if i >= n {
            break;
        }

        if trimmed[i] == b'"' {
            let val_start = i + 1;
            let val_end = find_unescaped_quote(trimmed, val_start)?;
            let val = &trimmed[val_start..val_end];
            if key == b"route" || key == b"path" || key == b"endpoint" {
                route = Some(val);
            }
            i = val_end + 1;
        } else {
            let val_start = i;
            while i < n
                && trimmed[i] != b','
                && trimmed[i] != b'}'
                && !trimmed[i].is_ascii_whitespace()
            {
                i += 1;
            }
            let raw_num = &trimmed[val_start..i];
            if key == b"status" || key == b"code" {
                status = parse_u16_fast(raw_num);
            } else if key == b"latency_us" || key == b"duration_us" {
                latency_us = parse_u64_fast(raw_num);
            } else if key == b"latency_ms" || key == b"duration_ms" {
                latency_us = parse_f64_ms_to_us(raw_num);
            }
        }

        if route.is_some() && status.is_some() && latency_us.is_some() {
            break;
        }
    }

    Some(ParsedRecord {
        route: route.unwrap_or(b"/unknown"),
        status: status?,
        latency_us: latency_us?,
    })
}

#[inline]
fn trim_ascii(mut s: &[u8]) -> &[u8] {
    while let Some(&first) = s.first() {
        if first.is_ascii_whitespace() {
            s = &s[1..];
        } else {
            break;
        }
    }
    while let Some(&last) = s.last() {
        if last.is_ascii_whitespace() {
            s = &s[..s.len() - 1];
        } else {
            break;
        }
    }
    s
}

#[inline]
fn find_unescaped_quote(buf: &[u8], mut idx: usize) -> Option<usize> {
    let n = buf.len();
    while idx < n {
        let b = buf[idx];
        if b == b'"' {
            return Some(idx);
        }
        if b == b'\\' {
            idx += 2;
            continue;
        }
        idx += 1;
    }
    None
}

#[inline]
fn parse_u16_fast(bytes: &[u8]) -> Option<u16> {
    if bytes.is_empty() || bytes.len() > 5 {
        return None;
    }
    let mut acc: u32 = 0;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc * 10 + u32::from(b - b'0');
    }
    u16::try_from(acc).ok()
}

#[inline]
fn parse_u64_fast(bytes: &[u8]) -> Option<u64> {
    if bytes.is_empty() || bytes.len() > 19 {
        return None;
    }
    let mut acc: u64 = 0;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc.checked_mul(10)?.checked_add(u64::from(b - b'0'))?;
    }
    Some(acc)
}

#[inline]
fn parse_f64_ms_to_us(bytes: &[u8]) -> Option<u64> {
    if let Some(int_ms) = parse_u64_fast(bytes) {
        return int_ms.checked_mul(1_000);
    }
    let s = std::str::from_utf8(bytes).ok()?;
    let ms: f64 = s.parse().ok()?;
    if !ms.is_finite() || ms < 0.0 {
        return None;
    }
    Some((ms * 1_000.0).round() as u64)
}
