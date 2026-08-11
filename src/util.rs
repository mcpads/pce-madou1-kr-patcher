//! Tiny shared utilities used by CLI command modules.

/// Parse a `u16` accepting decimal, `0x...` / `0X...`, or `$...` hex.
pub fn parse_u16(s: &str) -> Result<u16, String> {
    let (radix, body) = strip_radix(s);
    u16::from_str_radix(body, radix).map_err(|e| format!("{s}: {e}"))
}

/// Parse a `u32` with the same rules as [`parse_u16`].
pub fn parse_u32(s: &str) -> Result<u32, String> {
    let (radix, body) = strip_radix(s);
    u32::from_str_radix(body, radix).map_err(|e| format!("{s}: {e}"))
}

/// Parse a `usize` with the same rules as [`parse_u16`].
pub fn parse_usize(s: &str) -> Result<usize, String> {
    let (radix, body) = strip_radix(s);
    usize::from_str_radix(body, radix).map_err(|e| format!("{s}: {e}"))
}

fn strip_radix(s: &str) -> (u32, &str) {
    if let Some(rest) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        (16, rest)
    } else if let Some(rest) = s.strip_prefix('$') {
        (16, rest)
    } else {
        (10, s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_decimal() {
        assert_eq!(parse_u16("42").unwrap(), 42);
        assert_eq!(parse_usize("0").unwrap(), 0);
    }

    #[test]
    fn parses_0x_hex() {
        assert_eq!(parse_u16("0xE000").unwrap(), 0xE000);
        assert_eq!(parse_u16("0X10").unwrap(), 16);
        assert_eq!(parse_usize("0xff").unwrap(), 255);
    }

    #[test]
    fn parses_dollar_hex() {
        assert_eq!(parse_u16("$8000").unwrap(), 0x8000);
        assert_eq!(parse_usize("$100").unwrap(), 256);
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_u16("not-a-number").is_err());
        assert!(parse_u16("0xZZZZ").is_err());
        assert!(parse_u32("0xFFFFFFFF").is_ok());
    }
}
