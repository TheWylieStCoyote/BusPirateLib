//! Parsing hex from the command line.
//!
//! Users type bytes in whatever form is at hand — `0x50`, `50`, `ff00ff`,
//! `cc-be`, `de ad be ef` — and clap hands them over as separate arguments or
//! as one string depending on quoting. This normalises all of it, and refuses
//! to guess when the input is ambiguous.

/// Parse a run of bytes from one or more arguments.
///
/// Separators (spaces, dashes, colons, underscores) are ignored, so
/// `de-ad be:ef` and `deadbeef` are the same. A `0x` prefix is accepted on the
/// whole run or on individual groups.
pub fn parse_bytes(args: &[String]) -> Result<Vec<u8>, String> {
    let joined: String = args.join(" ");
    let cleaned: String = joined
        .chars()
        .filter(|c| !matches!(c, ' ' | '-' | ':' | '_' | ','))
        .collect();

    // Strip a 0x prefix wherever it survived the join.
    let cleaned = cleaned.replace("0x", "").replace("0X", "");

    if cleaned.is_empty() {
        return Ok(Vec::new());
    }
    if let Some(bad) = cleaned.chars().find(|c| !c.is_ascii_hexdigit()) {
        return Err(format!("{bad:?} is not a hex digit (in {joined:?})"));
    }
    // An odd digit count is genuinely ambiguous: "abc" could be 0x0a 0xbc or
    // 0xab 0x0c. Refuse rather than pick one.
    if !cleaned.len().is_multiple_of(2) {
        return Err(format!(
            "{joined:?} has an odd number of hex digits ({}); \
             a byte is two digits, so pad it",
            cleaned.len()
        ));
    }

    Ok(cleaned
        .as_bytes()
        .chunks(2)
        .map(|pair| {
            u8::from_str_radix(std::str::from_utf8(pair).expect("ascii"), 16).expect("validated")
        })
        .collect())
}

/// Parse a 7-bit I2C address.
///
/// Accepts `0x50` or `50`, both meaning the same thing — an address typed bare
/// is still hex, because that is how datasheets write them.
pub fn parse_address(text: &str) -> Result<u8, String> {
    let digits = text.trim_start_matches("0x").trim_start_matches("0X");
    let value =
        u16::from_str_radix(digits, 16).map_err(|_| format!("{text:?} is not a hex address"))?;

    if value > 0x7F {
        return Err(format!(
            "{text:?} is 0x{value:02x}, outside the 7-bit range 0x00-0x7f. \
             Addresses here are 7-bit; the read/write bit is added by the device."
        ));
    }
    Ok(value as u8)
}

/// Parse an `RRGGBB` colour.
pub fn parse_rgb(text: &str) -> Result<(u8, u8, u8), String> {
    let digits = text.trim_start_matches('#').trim_start_matches("0x");
    if digits.len() != 6 || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("{text:?} is not a 6-digit RRGGBB colour"));
    }
    let v = u32::from_str_radix(digits, 16).expect("validated");
    Ok((
        ((v >> 16) & 0xFF) as u8,
        ((v >> 8) & 0xFF) as u8,
        (v & 0xFF) as u8,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn accepts_the_forms_people_actually_type() {
        let expected = vec![0xde, 0xad, 0xbe, 0xef];
        for input in [
            vec!["deadbeef"],
            vec!["de", "ad", "be", "ef"],
            vec!["de-ad-be-ef"],
            vec!["de:ad:be:ef"],
            vec!["0xde", "0xad", "0xbe", "0xef"],
            vec!["0xdeadbeef"],
            vec!["DE", "AD", "BE", "EF"],
        ] {
            assert_eq!(parse_bytes(&args(&input)).unwrap(), expected, "{input:?}");
        }
    }

    #[test]
    fn empty_input_is_an_empty_run_not_an_error() {
        assert_eq!(parse_bytes(&[]).unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn odd_digit_counts_are_refused_rather_than_guessed() {
        // "abc" could be 0a bc or ab 0c; picking one silently would be worse
        // than failing.
        let e = parse_bytes(&args(&["abc"])).unwrap_err();
        assert!(e.contains("odd number"), "{e}");
    }

    #[test]
    fn non_hex_is_reported_with_the_offending_character() {
        let e = parse_bytes(&args(&["12", "zz"])).unwrap_err();
        assert!(e.contains('z'), "{e}");
    }

    #[test]
    fn addresses_are_hex_with_or_without_the_prefix() {
        assert_eq!(parse_address("0x50").unwrap(), 0x50);
        assert_eq!(parse_address("50").unwrap(), 0x50);
        assert_eq!(parse_address("7f").unwrap(), 0x7f);
    }

    #[test]
    fn eight_bit_addresses_are_rejected_with_an_explanation() {
        // A very common mistake: reading the 8-bit address off a datasheet.
        let e = parse_address("0xA0").unwrap_err();
        assert!(e.contains("7-bit"), "{e}");
    }

    #[test]
    fn colours_accept_hash_and_prefix() {
        assert_eq!(parse_rgb("ff0000").unwrap(), (255, 0, 0));
        assert_eq!(parse_rgb("#00ff00").unwrap(), (0, 255, 0));
        assert_eq!(parse_rgb("0x0000ff").unwrap(), (0, 0, 255));
        assert!(parse_rgb("fff").is_err());
    }
}
