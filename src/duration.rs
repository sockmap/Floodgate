use serde::{Deserialize, Deserializer, de::Error};
use std::time::Duration;

const UNITS: [(&str, f64); 5] = [
    ("ms", 0.001),
    ("s", 1.0),
    ("m", 60.0),
    ("h", 3600.0),
    ("d", 86400.0),
];

const LONGEST_SECONDS: f64 = 366.0 * 86400.0;

pub fn parse(text: &str) -> Result<Duration, String> {
    let trimmed = text.trim();
    let split = trimmed
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .ok_or_else(|| format!("\"{text}\" needs a unit: ms, s, m, h or d"))?;
    let (amount, unit) = trimmed.split_at(split);
    let amount: f64 = amount
        .parse()
        .map_err(|_| format!("\"{text}\" is not a duration such as \"10s\""))?;
    let scale = UNITS
        .iter()
        .find(|(name, _)| *name == unit.trim())
        .map(|(_, scale)| scale)
        .ok_or_else(|| format!("\"{text}\" has an unknown unit, use ms, s, m, h or d"))?;
    let seconds = amount * scale;
    if seconds > LONGEST_SECONDS {
        return Err(format!("\"{text}\" is longer than 366 days"));
    }
    Ok(Duration::from_secs_f64(seconds))
}

pub fn deserialize<'de, D: Deserializer<'de>>(source: D) -> Result<Duration, D::Error> {
    let text = String::deserialize(source)?;
    parse(&text).map_err(D::Error::custom)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_every_unit() {
        assert_eq!(parse("250ms").unwrap(), Duration::from_millis(250));
        assert_eq!(parse("1.5s").unwrap(), Duration::from_millis(1500));
        assert_eq!(parse("2m").unwrap(), Duration::from_secs(120));
        assert_eq!(parse("24h").unwrap(), Duration::from_secs(86400));
        assert_eq!(parse(" 1 d ").unwrap(), Duration::from_secs(86400));
    }

    #[test]
    fn rejects_malformed_text() {
        for text in [
            "",
            "10",
            "s",
            "-5s",
            "1.2.3s",
            "10 parsecs",
            "1e9s",
            "999999999d",
            "∞s",
        ] {
            assert!(parse(text).is_err(), "{text} was accepted");
        }
    }
}
